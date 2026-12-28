//! Repair requests remain private to the submitter and the service desk.
use nuages::prelude::*;

mod costs;
mod queue;
mod visits;

const REQUESTS: ResourceHandle<Ticket> = ResourceHandle::new("orchard.tickets");
const ASSETS: ResourceHandle<Ticket> = ResourceHandle::new("orchard.assets");
const PRIORITIZE: Action = Action::named("orchard.prioritize");
const RESOLVE: Action = Action::named("orchard.resolve");

// The label printed on the equipment is optional. Keep leading zeroes.
#[derive(ModelField)]
#[model_field(trim, normalize = str::to_ascii_uppercase, validate = AssetTag::validate)]
struct AssetTag(String);

impl AssetTag {
    fn validate(tag: &str) -> std::result::Result<(), &'static str> {
        if tag
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            Ok(())
        } else {
            Err("invalid_asset_tag")
        }
    }
}

#[derive(Model)]
#[model(name = "orchard.Ticket", table = "orchard_ticket", audit = Required,
        index(owner, status), index(status, follow_up), index(owner, id))]
#[schema(fields(
    id,
    subject,
    location,
    details,
    asset_tag(create_only),
    follow_up(create_only),
    estimated_cost(create_only),
    status(read_only),
    priority(read_only),
    version
))]
pub struct Ticket {
    pub id: Key<Self>,
    #[column(from_actor, on_delete = Restrict)]
    owner: Ref<User>,
    #[column(label = "Subject", max_len = 120)]
    subject: String,
    #[column(label = "Location", max_len = 80)]
    location: String,
    #[column(label = "Details", multiline)]
    details: String,
    #[column(label = "Status", max_len = 16, default = "open")]
    status: String,
    #[column(label = "Priority", default = 2, min = 1)]
    priority: i64,
    version: Revision,
    #[column(label = "Asset tag", max_len = 32)]
    asset_tag: Option<AssetTag>,
    // A requested local calendar day, not an appointment or a scheduled task.
    #[column(label = "Requested visit")]
    follow_up: Option<Date>,
    // A caller's estimate in USD. A zero quote differs from no quote.
    #[column(native, label = "Estimated cost (USD)")]
    estimated_cost: Option<Decimal<12, 2>>,
}

schema!(AssetRecord for Ticket, fields(id, subject, status, priority, asset_tag), read_only);

// Reuse the authorized caller's selection on both the API and the desk.
#[queryset(Ticket)]
impl TicketQueries {
    pub(super) fn open_repairs(self) -> Self {
        self.filter_with(|t| t.status.eq("open".into()))
    }
}

fn operator(actor: &Actor) -> bool {
    actor.is_staff() && actor.can("orchard.resolve")
}

impl Policy for Ticket {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        match actor {
            Some(a) if operator(a) => Filter::all(),
            Some(a) => a
                .key_for::<User>()
                .map_or_else(Filter::none, |k| Self::OWNER.belongs_to(k)),
            None => Filter::none(),
        }
    }
    fn can_create(actor: &Actor) -> bool {
        actor.key_for::<User>().is_some()
    }
    fn can_admin(actor: &Actor) -> bool {
        operator(actor)
    }
    fn can_view_history(&self, actor: &Actor) -> bool {
        operator(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        self.status == "open"
            && match action {
                Action::Edit => actor.key_for::<User>() == Some(self.owner.id()),
                PRIORITIZE => operator(actor) && self.priority > 1,
                RESOLVE => operator(actor),
                _ => false,
            }
    }
}

pub fn install(app: App) -> App {
    let tickets = REQUESTS
        .builder()
        // Keep the short operation names published by Orchard 0.2.
        .operation_prefix("tickets")
        .pages("/repairs/")
        .api("/api/repairs/")
        // Old clients reject new response keys. Each optional intake value
        // has its own read-only resource with the same ticket policy.
        .with_schema(
            Schema::new()
                .field(Ticket::ASSET_TAG, FieldOptions::new().redisplay_input())
                .field(Ticket::FOLLOW_UP, FieldOptions::new().redisplay_input())
                .field(
                    Ticket::ESTIMATED_COST,
                    FieldOptions::new().redisplay_input(),
                )
                .create_inputs(Form::new().validate_with(costs::check_estimate)),
        )
        .search(Ticket::SUBJECT)
        .filter_by(Ticket::STATUS)
        .order_by(Ticket::ID.desc())
        .action(PRIORITIZE, "prioritize", |_| {
            Ok(vec![Ticket::PRIORITY.set(1)])
        })
        .action(RESOLVE, "resolve", |_| {
            Ok(vec![Ticket::STATUS.set("resolved".into())])
        })
        .notify(RESOLVE)
        .admin(
            Admin::at("/admin/repairs/")
                .label("Repair desk")
                .fieldset(
                    "Repair request",
                    (Ticket::SUBJECT, Ticket::LOCATION, Ticket::DETAILS),
                )
                .fieldset(
                    "Equipment and visit",
                    (Ticket::ASSET_TAG, Ticket::FOLLOW_UP, Ticket::ESTIMATED_COST),
                )
                .column(Ticket::ID)
                .column(Ticket::SUBJECT)
                .column(Ticket::LOCATION)
                .column(Ticket::STATUS)
                .column(Ticket::PRIORITY)
                .action(PRIORITIZE)
                .action_label_for(PRIORITIZE, "Mark urgent")
                .action(RESOLVE)
                .action_label_for(RESOLVE, "Resolve")
                .history_with_names(),
        );
    let assets = ASSETS
        .builder()
        .read_as::<AssetRecord>()
        .api("/api/repair-assets/")
        .filter_by(Ticket::ASSET_TAG)
        .order_by(Ticket::ID.desc())
        .admin(
            Admin::at("/admin/repair-assets/")
                .label("Asset register")
                .read_only()
                .column(Ticket::ID)
                .column(Ticket::SUBJECT)
                .column(Ticket::ASSET_TAG)
                .column(Ticket::STATUS)
                .column(Ticket::PRIORITY),
        )
        .admin_page("queue", "Queue totals", queue::download);
    let app = visits::install(app.mount(tickets).mount(assets).route(queue::route()));
    costs::install(app)
}
