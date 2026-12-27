//! A local carrier example. The signed request records an immutable delivery
//! event and queues work. Only the worker publishes the buyer's notification.
use crate::{
    catalog::{self, List, PAGE_SIZE},
    models::{Membership, Organization, Purchase},
    orders,
};
use hmac::{Hmac, KeyInit, Mac};
use nuages::{
    dto,
    prelude::*,
    tasks::{Outcome, Retry as TaskRetry, Task, TaskContext, TaskInput, TaskKey},
};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::time::{Duration, SystemTime};

const NOTIFY: TaskKey = TaskKey::new("shop.delivery_notice", 1);
const GRANT: &str = "shop.delivery";
const SIGNATURE: &str = "x-shop-signature";
const TIMESTAMP: &str = "x-shop-timestamp";
const PROVIDER: &str = "demo-carrier";

/// Add a membership for a previously provisioned carrier operator. Existing
/// users' rights, including deactivated memberships, must remain unchanged.
pub async fn seed_carrier(app: &Application, username: &str) -> Result<serde_json::Value> {
    let user = app
        .auth()?
        .find_user(username)
        .await?
        .key_for::<User>()
        .ok_or(Error::Forbidden)?;
    let mut cmd = app.command(user).await?;
    permitted(cmd.actor())?;
    let org = cmd
        .lock_one(&Organization::filter(|o| o.slug.eq("demo".into())))
        .await?;
    cmd.scope(org.id)?;
    let (member, _) = cmd
        .get_or_create([Membership::USER.set(Ref::new(user))], [])
        .await?;
    check_operator(&member)?;
    cmd.commit().await?;
    Ok(serde_json::json!({"organization_id": org.id, "operator_id": user}))
}

#[derive(Model)]
#[model(name = "shop.DeliveryEvent", table = "shop_delivery_event", scope = organization,
    unique(organization, provider, event_id))]
pub struct DeliveryEvent {
    pub id: Key<Self>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(max_len = 32)]
    pub provider: String,
    #[column(max_len = 64)]
    pub event_id: String,
    #[column(on_delete = Restrict)]
    pub purchase: Ref<Purchase>,
    #[column(max_len = 16)]
    pub status: String,
}

#[derive(Model)]
#[model(name = "shop.DeliveryNotice", table = "shop_delivery_notice", scope = organization,
    unique(organization, event), index(organization, purchase, id))]
pub struct DeliveryNotice {
    pub id: Key<Self>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(on_delete = Restrict)]
    pub event: Ref<DeliveryEvent>,
    #[column(on_delete = Restrict)]
    pub purchase: Ref<Purchase>,
    #[column(max_len = 16)]
    pub status: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Delivery {
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,64}$"))]
    event_id: String,
    order_id: Key<Purchase>,
    status: Status,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Status {
    Shipped,
    Delivered,
}

#[derive(Serialize, schemars::JsonSchema)]
struct Notice {
    id: Key<DeliveryNotice>,
    status: String,
}

pub(super) fn register(app: App) -> App {
    // Workers and migration commands use the same definitions even when
    // no inbound signing key is installed in the current process.
    app.model::<DeliveryEvent>()
        .model::<DeliveryNotice>()
        .task(Task::idempotent(
            NOTIFY,
            TaskRetry::new(4, Duration::from_secs(1), Duration::from_secs(30)),
            notify,
        ))
        .route(
            Route::get(
                "shop.deliveries",
                "/api/organizations/{org}/orders/{id}/deliveries/",
                dto::response::<List<Notice>>,
                history,
            )
            .paged(),
        )
}

/// This example trusts a single configured carrier for one organization.
/// The webhook cannot select its own service account or organization.
pub fn with_carrier(app: App, org: Key<Organization>, operator: Key<User>, key: [u8; 32]) -> App {
    let hook = Webhook::new(operator, &[SIGNATURE, TIMESTAMP], move |request| {
        let sent = request.header(TIMESTAMP)?;
        let timestamp: u64 = sent.parse().map_err(|_| Error::Forbidden)?;
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|_| Error::Internal)?
            .as_secs();
        if timestamp.to_string() != sent || now.abs_diff(timestamp) > 300 {
            return Err(Error::Forbidden);
        }
        let mut bytes = [0u8; 32];
        hex::decode_to_slice(request.header(SIGNATURE)?, &mut bytes)
            .map_err(|_| Error::Forbidden)?;
        let mut mac = Hmac::<Sha256>::new_from_slice(&key).map_err(|_| Error::Internal)?;
        mac.update(format!("v1.{PROVIDER}.{org}.{sent}.").as_bytes());
        mac.update(request.body());
        mac.verify_slice(&bytes).map_err(|_| Error::Forbidden)
    })
    .command_timeout(Duration::from_secs(5));
    // Keep timing local to the request, including rejected carrier calls.
    // Completion measures response preparation, not transfer or queue time.
    struct Started(std::time::Instant);
    let timing = Middleware::provide(|_| async { Ok(Started(std::time::Instant::now())) })
        .on_response(|request, _, headers| {
            if request.route_name() == Some("shop.carrier")
                && let Some(started) = request.request_data::<Started>()
            {
                headers.set(
                    "X-App-Carrier-Ms",
                    &started.0.elapsed().as_millis().to_string(),
                )?;
            }
            Ok(())
        });
    app.middleware(timing).route(
        Route::webhook(
            "shop.carrier",
            "/hooks/carrier/",
            hook,
            dto::request::<Delivery>,
            move |cmd, event: Delivery| Box::pin(receive(cmd, org, event)),
        )
        .body_limit(8192)
        .read_timeout(Duration::from_secs(4)),
    )
}

/// Missing all three options keeps the inbound route disabled. Do not
/// silently ignore partial configuration or print any secret value.
pub fn from_env(app: App) -> Result<App> {
    let read = |key| match std::env::var(key) {
        Ok(v) => Ok(Some(v)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(_) => Err(Error::Invalid("invalid carrier configuration")),
    };
    match (
        read("SHOP_CARRIER_ORG")?,
        read("SHOP_CARRIER_USER")?,
        read("SHOP_CARRIER_KEY")?,
    ) {
        (None, None, None) => Ok(app),
        (Some(org), Some(operator), Some(secret)) => {
            let mut key = [0u8; 32];
            hex::decode_to_slice(secret, &mut key)
                .map_err(|_| Error::Invalid("invalid SHOP_CARRIER_KEY"))?;
            Ok(with_carrier(app, org.parse()?, operator.parse()?, key))
        }
        _ => Err(Error::Invalid(
            "set SHOP_CARRIER_ORG, SHOP_CARRIER_USER and SHOP_CARRIER_KEY together",
        )),
    }
}

fn permitted(actor: &Actor) -> Result<()> {
    if actor.is_staff() && actor.can(GRANT) {
        Ok(())
    } else {
        Err(Error::Forbidden)
    }
}

fn check_operator(member: &Membership) -> Result<()> {
    if member.active && !member.can_order && member.approval_role.is_none() {
        Ok(())
    } else {
        Err(Error::Forbidden)
    }
}

async fn receive(cmd: &mut Command, org: Key<Organization>, event: Delivery) -> Result<()> {
    permitted(cmd.actor())?;
    check_operator(&catalog::membership(cmd, org).await?)?;
    let order = cmd.get(&Purchase::query(), event.order_id).await?;
    let status = match event.status {
        Status::Shipped => "shipped",
        Status::Delivered => "delivered",
    };
    let (row, created) = cmd
        .get_or_create(
            [
                DeliveryEvent::PROVIDER.set(PROVIDER.to_owned()),
                DeliveryEvent::EVENT_ID.set(event.event_id),
            ],
            [
                DeliveryEvent::PURCHASE.set(Ref::new(order.id)),
                DeliveryEvent::STATUS.set(status.to_owned()),
            ],
        )
        .await?;
    if row.purchase.id() != order.id || row.status != status {
        return Err(Error::Conflict("delivery_event_reused"));
    }
    if created {
        cmd.record(
            row.id,
            "shop.delivery_received",
            &["purchase", "status"],
            1,
            false,
        )
        .await?;
        cmd.enqueue(NOTIFY, row.id, 1).await?;
    }
    Ok(())
}

async fn notify(ctx: TaskContext) -> Outcome {
    match publish(&ctx).await {
        Ok(()) => Outcome::Done,
        Err(Error::Forbidden | Error::NotFound | Error::LoginRequired | Error::Invalid(_)) => {
            Outcome::Stop
        }
        // No external effects. A redelivery finds the same notice even
        // when a previous worker lost the commit acknowledgement.
        Err(_) => Outcome::Retry,
    }
}

async fn publish(ctx: &TaskContext) -> Result<()> {
    let TaskInput::Command {
        model,
        object,
        revision: 1,
    } = ctx.input()
    else {
        return Err(Error::Forbidden);
    };
    if model != DeliveryEvent::NAME {
        return Err(Error::Forbidden);
    }
    let (mut cmd, member) = ctx
        .member_command::<Organization, Membership, User>(Membership::USER, Membership::ACTIVE)
        .await?;
    permitted(cmd.actor())?;
    check_operator(&member)?;
    let event = cmd
        .get(
            &DeliveryEvent::query(),
            Key::<DeliveryEvent>::from_object_id(*object)?,
        )
        .await?;
    let (notice, created) = cmd
        .get_or_create(
            [DeliveryNotice::EVENT.set(Ref::new(event.id))],
            [
                DeliveryNotice::PURCHASE.set(event.purchase),
                DeliveryNotice::STATUS.set(event.status),
            ],
        )
        .await?;
    if created {
        cmd.record(
            notice.id,
            "shop.delivery_published",
            &["purchase", "status"],
            1,
            false,
        )
        .await?;
    }
    cmd.commit().await
}

async fn history(ctx: Context) -> Result<Response> {
    let mut cmd = ctx.snapshot().await?;
    let member = catalog::membership(&mut cmd, ctx.path_key("org")?).await?;
    let order = cmd
        .get(&orders::owned_by(member.user), ctx.path_key("id")?)
        .await?;
    let notices = DeliveryNotice::filter(|r| r.purchase.belongs_to(order.id)).desc(|r| r.id);
    let rows = cmd.page(&notices, ctx.page()?, PAGE_SIZE).await?;
    cmd.commit().await?;
    ctx.json(List {
        items: rows
            .items
            .into_iter()
            .map(|row| Notice {
                id: row.id,
                status: row.status,
            })
            .collect(),
        page: rows.page,
        has_next: rows.has_next,
    })
}
