//! Staff sell a single admission per badge and talk. The public schedule
//! and the existing performance reservations keep their own access policies.
use super::{Event, editor};
use nuages::{dto, prelude::*};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[cfg(all(test, feature = "sqlite"))]
mod volume;

type Usd = Decimal<18, 2>;
const PAGE_SIZE: u32 = 20;

#[derive(Model)]
#[model(name = "agenda.Talk", table = "agenda_talk", index(event, price_usd), check(remaining <= capacity))]
#[schema(fields(
    id,
    event(read_only),
    title,
    track,
    price_usd,
    capacity,
    remaining(read_only)
))]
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
    capacity: u32,
    #[column(min = 0)]
    remaining: u32,
}

#[derive(Model)]
#[model(
    name = "agenda.Admission",
    table = "agenda_admission",
    unique(talk, badge),
    index(event, badge)
)]
// This is a storage model. The staff report needs COUNT(DISTINCT badge).
// Only the command form accepts a badge, and the receipt never returns it.
#[schema(fields(
    id,
    talk(read_only),
    badge(create_only),
    event(read_only),
    paid_usd(read_only)
))]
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

// The URL supplies the event and the command sets the initial balance.
// No declared field grants access to the staff-only operation.
fn submission() -> Form {
    Form::for_model::<Talk>().fields(|t| {
        (
            t.title.input(Input::non_blank),
            t.track.input(|i| i.pattern(CODE)),
            t.price_usd.input(Input::non_negative),
            t.capacity,
        )
    })
}

const CODE: &str = r"^[A-Za-z0-9_-]+$";

fn check_in() -> Form {
    Form::new().field(Input::for_create(Admission::BADGE).pattern(CODE).secret())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewTalk {
    title: String,
    track: String,
    price_usd: Usd,
    capacity: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckIn {
    badge: String,
}

#[derive(Serialize, JsonSchema)]
struct Summary {
    id: Key<Talk>,
    title: String,
    price_usd: Usd,
}

impl Summary {
    fn new(id: Key<Talk>, title: String, price_usd: Usd) -> Self {
        Self {
            id,
            title,
            price_usd,
        }
    }
}

#[derive(Serialize, JsonSchema)]
struct Receipt {
    id: Key<Admission>,
    talk: Key<Talk>,
    paid_usd: Usd,
}

impl From<Admission> for Receipt {
    fn from(row: Admission) -> Self {
        Self {
            id: row.id,
            talk: row.talk.id(),
            paid_usd: row.paid_usd,
        }
    }
}

#[derive(Serialize, JsonSchema)]
struct Listing {
    #[serde(flatten)]
    talk: Summary,
    track: String,
    capacity: u32,
    remaining: u32,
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
    event: Key<Event>,
    attendees: i64,
    admissions: i64,
    total_usd: Usd,
    highest: Summary,
    items: Vec<RankedTalk>,
    page: u32,
    has_next: bool,
}

/// Install the admission models and operations on an existing Agenda
/// schedule. A staged upgrade can add their CHECKs before other modules.
pub fn register(app: App) -> App {
    app.commands()
        .model::<Talk>()
        .model::<Admission>()
        .route(
            Route::post(
                "talk.create",
                "/api/events/{event}/talks/",
                submission(),
                dto::response::<Summary>,
                create,
            )
            .created(),
        )
        .route(
            Route::post(
                "talk.admit",
                "/api/talks/{talk}/admissions/",
                check_in(),
                dto::response::<Receipt>,
                admit,
            )
            .created(),
        )
        .route(
            Route::get(
                "talk.report",
                "/api/events/{event}/report/",
                dto::response::<Report>,
                report,
            )
            .paged(),
        )
}

/// Opt in to read-only reconciliation across events. This is separate from
/// the staff role that operates the scanner. Never include a badge in an
/// admin list, detail, search, or edit form.
#[cfg(feature = "html")]
pub fn admission_desk(admin: &mut AdminSite) {
    admin
        .register::<Talk>()
        .at("/admin/talks/")
        .label("입장 대상 발표")
        .list(|t| (t.id, t.title, t.track))
        .search(|t| t.title)
        .read_only();
    admin
        .register::<Admission>()
        .at("/admin/admissions/")
        .label("입장 내역")
        .list(|a| (a.id, a.paid_usd))
        .related(|a| a.talk.title)
        .read_only();
}

/// Add the desk's forward-only talk list to an Agenda app. Use a separate,
/// stable secret across replicas. The price and talk ID are visible in links.
pub fn talk_directory(key: CursorKey) -> Route {
    let key = Arc::new(key);
    Route::get(
        "talk.directory",
        "/api/events/{event}/talks/",
        dto::response::<Directory>,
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

fn track_filter(value: &str) -> Result<()> {
    let field = Talk::TRACK.field();
    if value.is_empty()
        || field.validate_text(value).is_err()
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(Error::field(field.name, "invalid_value"));
    }
    Ok(())
}

type ListRow = (Key<Talk>, String, Usd, String, u32, u32);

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

fn by_price(event: Key<Event>) -> QuerySet<Talk> {
    Talk::filter(|t| t.event.belongs_to(event)).order_by(|row| row.price_usd)
}

fn directory_query(
    event: Key<Event>,
    track: Option<&str>,
    admitted: Option<bool>,
) -> Result<QuerySet<Talk>> {
    let mut talks = by_price(event);
    if let Some(track) = track {
        track_filter(track)?;
        talks = talks.filter_expr(Talk::TRACK.eq(track));
    }
    if let Some(admitted) = admitted {
        // Count each talk once regardless of the number of scanned badges.
        // Check the copied event on the receipt as well as its talk key.
        let scanned = Admission::query()
            .subquery::<Talk>()
            .related(Admission::TALK)?
            .where_outer(Admission::EVENT, Compare::Eq, Talk::EVENT)?
            .exists();
        talks = talks.filter_expr(if admitted { scanned } else { !scanned });
    }
    Ok(talks)
}

async fn directory(ctx: Context, key: Arc<CursorKey>) -> Result<Response> {
    // Each page rechecks the desk and receipt filters on the same snapshot.
    let mut cmd = management(ctx.snapshot().await?)?;
    let track = ctx.query::<&str>("track")?;
    let admitted = ctx.query::<bool>("admitted")?;
    let talks = directory_query(ctx.path_key::<Event>("event")?, track, admitted)?;
    let page = talks
        .project_with(|t| (t.id, t.title, t.price_usd, t.track, t.capacity, t.remaining))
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
    let capacity = input.capacity;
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

    // The conditional UPDATE serializes contenders for the last seat.
    // Check the badge after that decision, including when the room is full.
    let available = Talk::filter(|t| t.id.eq(id) & t.remaining.gt(0));
    let claimed = cmd
        .update_where(
            &available,
            vec![Talk::REMAINING.set_expr(Talk::REMAINING.expr() - 1)],
        )
        .await?;
    let prior = Admission::filter(|a| a.talk.belongs_to(id) & a.badge.eq(badge.clone()));
    if let Some(receipt) = cmd.first(&prior).await? {
        cmd.rollback().await?;
        return ctx.json(Receipt::from(receipt));
    }
    let talk = cmd.get(&Talk::query(), id).await?;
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
    let version = i64::from(talk.capacity)
        .checked_sub(i64::from(talk.remaining))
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
            &Admission::filter(|a| a.event.belongs_to(event)),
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
        event,
        attendees,
        admissions,
        total_usd: total.unwrap_or(Usd::from_scaled(0)?),
        highest: Summary::new(highest.id, highest.title, highest.price_usd),
        items,
        page,
        has_next: ranked.has_next,
    })
}
