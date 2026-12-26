//! Staff sell a single admission per badge and talk. The public schedule
//! and the existing performance reservations keep their own access policies.
use super::{Event, editor};
use nuages::prelude::*;
use schemars::{JsonSchema, generate::SchemaSettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

#[cfg(all(test, feature = "sqlite"))]
mod volume;

type Usd = Decimal<18, 2>;
const PAGE_SIZE: u32 = 20;

#[derive(Model)]
#[model(name = "agenda.Talk", table = "agenda_talk", index(event, price_usd), check(remaining <= capacity))]
struct Talk {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    event: Ref<Event>,
    #[column(max_len = 120)]
    title: String,
    #[column(max_len = 48)]
    track: String,
    price_usd: Usd,
    #[column(min = 1)]
    capacity: i64,
    #[column(min = 0)]
    remaining: i64,
}

#[derive(Model)]
#[model(
    name = "agenda.Admission",
    table = "agenda_admission",
    unique(talk, badge),
    index(event, badge)
)]
struct Admission {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    talk: Ref<Talk>,
    #[column(max_len = 48)]
    badge: String,
    // The command copies both from the same locked talk. A caller cannot
    // supply a different event or change the amount on a retry.
    #[column(on_delete = Restrict)]
    event: Ref<Event>,
    paid_usd: Usd,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct NewTalk {
    #[schemars(length(min = 1, max = 120))]
    title: String,
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,48}$"))]
    track: String,
    #[schemars(
        with = "String",
        regex(pattern = r"^(0|[1-9][0-9]{0,15})(\.[0-9]{1,2})?$")
    )]
    price_usd: Usd,
    #[schemars(range(min = 1))]
    capacity: u32,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CheckIn {
    #[schemars(regex(pattern = "^[A-Za-z0-9_-]{1,48}$"))]
    badge: String,
}

#[derive(Serialize, JsonSchema)]
struct Summary {
    id: String,
    title: String,
    price_usd: String,
}

impl Summary {
    fn new(id: Key<Talk>, title: String, price_usd: Usd) -> Self {
        Self {
            id: id.to_string(),
            title,
            price_usd: price_usd.to_string(),
        }
    }
}

#[derive(Serialize, JsonSchema)]
struct Receipt {
    id: String,
    talk: String,
    paid_usd: String,
}

impl From<Admission> for Receipt {
    fn from(row: Admission) -> Self {
        Self {
            id: row.id.to_string(),
            talk: row.talk.id().to_string(),
            paid_usd: row.paid_usd.to_string(),
        }
    }
}

#[derive(Serialize, JsonSchema)]
struct Listing {
    #[serde(flatten)]
    talk: Summary,
    track: String,
    capacity: i64,
    remaining: i64,
}

#[derive(Serialize, JsonSchema)]
struct Directory {
    items: Vec<Listing>,
    next: Option<String>,
}

#[derive(Serialize, JsonSchema)]
struct RankedTalk {
    #[serde(flatten)]
    listing: Listing,
    price_rank: i64,
}

#[derive(Serialize, JsonSchema)]
struct Report {
    event: String,
    attendees: i64,
    admissions: i64,
    total_usd: String,
    highest: Summary,
    items: Vec<RankedTalk>,
    page: u32,
    has_next: bool,
}

fn schema<T: JsonSchema>() -> Value {
    let mut settings = SchemaSettings::draft2020_12();
    settings.inline_subschemas = true;
    settings.meta_schema = None;
    settings
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

pub(super) fn register(app: App) -> App {
    app.commands()
        .model::<Talk>()
        .model::<Admission>()
        .route(
            Route::post(
                "talk.create",
                "/api/events/{event}/talks/",
                schema::<NewTalk>,
                schema::<Summary>,
                create,
            )
            .created(),
        )
        .route(
            Route::post(
                "talk.admit",
                "/api/talks/{talk}/admissions/",
                schema::<CheckIn>,
                schema::<Receipt>,
                admit,
            )
            .created(),
        )
        .route(
            Route::get(
                "talk.report",
                "/api/events/{event}/report/",
                schema::<Report>,
                report,
            )
            .paged(),
        )
}

/// Add the desk's forward-only talk list to an Agenda app. Use a separate,
/// stable secret across replicas. The price and talk ID are visible in links.
pub fn talk_directory(key: CursorKey) -> Route {
    let key = Arc::new(key);
    Route::get(
        "talk.directory",
        "/api/events/{event}/talks/",
        schema::<Directory>,
        move |ctx| directory(ctx, key.clone()),
    )
    .query("track")
    .query(QueryParam::boolean("admitted"))
    .query("after")
}

fn management(command: Command) -> Result<Command> {
    if !editor(command.actor()) {
        return Err(Error::Forbidden);
    }
    Ok(command)
}

fn code(name: &str, value: &str) -> Result<()> {
    if !(1..=48).contains(&value.len())
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(Error::field(name, "invalid_value"));
    }
    Ok(())
}

type ListRow = (Key<Talk>, String, Usd, String, i64, i64);

impl From<ListRow> for Listing {
    fn from((id, title, price, track, capacity, remaining): ListRow) -> Self {
        Listing {
            talk: Summary::new(id, title, price),
            track,
            capacity,
            remaining,
        }
    }
}

fn by_price(event: Key<Event>) -> Query<Talk> {
    Query::new(Talk::EVENT.belongs_to(event)).order_by(Talk::PRICE_USD.desc())
}

fn directory_query(
    event: Key<Event>,
    track: Option<&str>,
    admitted: Option<bool>,
) -> Result<Query<Talk>> {
    let mut talks = by_price(event);
    if let Some(track) = track {
        code("track", track)?;
        talks = talks.filter(Talk::TRACK.eq(track.to_owned()));
    }
    if let Some(admitted) = admitted {
        // Count each talk once regardless of the number of scanned badges.
        // Check the copied event on the receipt as well as its talk key.
        let scanned = Admission::query()
            .subquery::<Talk>()
            .related(Admission::TALK)?
            .where_outer(Admission::EVENT, Compare::Eq, Talk::EVENT)?
            .exists();
        talks = talks.filter(if admitted { scanned } else { !scanned });
    }
    Ok(talks)
}

async fn directory(ctx: Context, key: Arc<CursorKey>) -> Result<Response> {
    // Each page rechecks the desk and receipt filters on the same snapshot.
    let mut cmd = management(ctx.snapshot().await?)?;
    let track = ctx.query::<&str>("track")?;
    let admitted = ctx.query::<bool>("admitted")?;
    let talks = directory_query(ctx.path_key::<Event>("event")?, track, admitted)?;
    let t = Talk::cols();
    let page = talks
        .project((t.id, t.title, t.price_usd, t.track, t.capacity, t.remaining))
        .cursor_page(&mut cmd, &key, ctx.query("after")?, PAGE_SIZE)
        .await?;
    cmd.commit().await?;
    let next = page
        .next
        .as_deref()
        .map(|after| {
            let mut params = vec![("after", after)];
            if let Some(track) = track {
                params.push(("track", track));
            }
            if let Some(admitted) = admitted {
                params.push(("admitted", if admitted { "true" } else { "false" }));
            }
            ctx.url_for_query(ctx.route_name(), &[("event", ctx.param("event")?)], &params)
        })
        .transpose()?;
    ctx.json(Directory {
        items: page.items.into_iter().map(Listing::from).collect(),
        next,
    })
}

async fn create(mut ctx: Context) -> Result<Response> {
    let mut cmd = management(ctx.command().await?)?;
    let event = ctx.path_key::<Event>("event")?;
    let input: NewTalk = ctx.input()?;
    code("track", &input.track)?;
    if input.title.trim().is_empty()
        || input.title.contains('\0')
        || input.title.chars().count() > 120
    {
        return Err(Error::field("title", "invalid_value"));
    }
    if input.price_usd.scaled() < 0 {
        return Err(Error::field("price_usd", "too_small"));
    }
    if input.capacity == 0 {
        return Err(Error::field("capacity", "too_small"));
    }
    let capacity = i64::from(input.capacity);
    let talk = cmd
        .insert(vec![
            Talk::EVENT.set(Ref::new(event)),
            Talk::TITLE.set(input.title),
            Talk::TRACK.set(input.track),
            Talk::PRICE_USD.set(input.price_usd),
            Talk::CAPACITY.set(capacity),
            Talk::REMAINING.set(capacity),
        ])
        .await?;
    cmd.record(
        talk.id,
        "create",
        &[
            "event",
            "title",
            "track",
            "price_usd",
            "capacity",
            "remaining",
        ],
        1,
        false,
    )
    .await?;
    cmd.commit().await?;
    Response::json(201, Summary::new(talk.id, talk.title, talk.price_usd))
}

async fn admit(mut ctx: Context) -> Result<Response> {
    let mut cmd = management(ctx.command().await?)?;
    let id = ctx.path_key::<Talk>("talk")?;
    let CheckIn { badge } = ctx.input()?;
    code("badge", &badge)?;

    // The conditional UPDATE serializes contenders for the last seat.
    // Check the badge after that decision, including when the room is full.
    let available = Query::new(Talk::ID.eq(id).and(Talk::REMAINING.gt(0)));
    let claimed = cmd
        .update_where(
            &available,
            vec![Talk::REMAINING.set_expr(Talk::REMAINING.expr() - 1)],
        )
        .await?;
    let prior = Query::new(
        Admission::TALK
            .belongs_to(id)
            .and(Admission::BADGE.eq(badge.clone())),
    );
    if let Some(receipt) = cmd.first(&prior).await? {
        cmd.rollback().await?;
        return ctx.json(Receipt::from(receipt));
    }
    let talk = cmd.get(&Query::<Talk>::new(Filter::all()), id).await?;
    if claimed == 0 {
        return Err(Error::Conflict("sold_out"));
    }
    let receipt = cmd
        .insert(vec![
            Admission::TALK.set(Ref::new(id)),
            Admission::BADGE.set(badge),
            Admission::EVENT.set(talk.event),
            Admission::PAID_USD.set(talk.price_usd),
        ])
        .await?;
    let version = talk
        .capacity
        .checked_sub(talk.remaining)
        .and_then(|used| used.checked_add(1))
        .ok_or(Error::Storage)?;
    cmd.record(id, "admit", &["remaining"], version, false)
        .await?;
    cmd.record(
        receipt.id,
        "admit",
        &["talk", "event", "badge", "paid_usd"],
        1,
        true,
    )
    .await?;
    cmd.commit().await?;
    Response::json(201, Receipt::from(receipt))
}

async fn report(ctx: Context) -> Result<Response> {
    // Read the actor, admissions, remaining seats and prices at one point
    // in time, even when a concurrent request claims a seat between reads.
    let mut cmd = management(ctx.snapshot().await?)?;
    let event = ctx.path_key::<Event>("event")?;
    let page = ctx.page()?;
    let talks = by_price(event);
    let highest = cmd.first(&talks).await?.ok_or(Error::NotFound)?;
    // Count each badge once across talks. Revenue counts every admission.
    // These reductions never multiply rows by joining the two collections.
    let (attendees, admissions, total) = cmd
        .aggregate(
            &Query::new(Admission::EVENT.belongs_to(event)),
            (
                Admission::BADGE.count_distinct(),
                Admission::ID.count(),
                Admission::PAID_USD.sum(),
            ),
        )
        .await?;
    let ranked = cmd
        .ranked_page(
            talks
                .project((
                    Talk::ID,
                    Talk::TITLE,
                    Talk::PRICE_USD,
                    Talk::CAPACITY,
                    Talk::REMAINING,
                ))
                .partition_by(Talk::TRACK, Ranking::DenseRank),
            page,
            PAGE_SIZE,
        )
        .await?;
    cmd.commit().await?;
    let items = ranked
        .items
        .into_iter()
        .map(|row| {
            let (id, title, price_usd, capacity, remaining) = row.value;
            RankedTalk {
                listing: Listing::from((id, title, price_usd, row.partition, capacity, remaining)),
                price_rank: row.rank,
            }
        })
        .collect();
    ctx.json(Report {
        event: event.to_string(),
        attendees,
        admissions,
        total_usd: total.unwrap_or(Usd::from_scaled(0)?).to_string(),
        highest: Summary::new(highest.id, highest.title, highest.price_usd),
        items,
        page,
        has_next: ranked.has_next,
    })
}
