//! Relation fixtures share the storage runner's real application and database.
mod annotations;
mod deferred;
mod eager;
mod loaded;
mod named;
mod paths;
mod unique;
use nuages::prelude::*;
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};
use tracing_subscriber::prelude::*;

#[derive(Model)]
#[model(name = "lineup.Team", table = "rel_team", has_many(shows = Show::TEAM))]
struct Team {
    id: UuidKey<Self>,
    name: String,
}

#[derive(Model)]
#[model(name = "lineup.Speaker", table = "rel_speaker", scope = owner, has_many(reviews = Review::SPEAKER))]
struct Speaker {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    owner: UuidRef<Team>,
    name: Option<String>,
    listed: bool,
    profile: Option<nuages::data::JsonDocument>,
    #[column(private)]
    notes: Option<String>,
}

#[derive(Model)]
#[model(name = "lineup.Show", table = "rel_show", scope = team,
        has_many(tickets = Ticket::SHOW),
        many_to_many(speakers = Speaker, through = paths::SPEAKERS))]
struct Show {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    team: UuidRef<Team>,
    name: String,
    #[column(on_delete = Restrict)]
    lead: Option<UuidRef<Speaker>>,
    priority: Option<i64>,
    open: bool,
}

#[derive(Model)]
#[model(name = "lineup.Ticket", table = "rel_ticket", scope = team)]
struct Ticket {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    team: UuidRef<Team>,
    #[column(on_delete = Restrict)]
    show: Option<Ref<Show>>,
    seat: i64,
    valid: bool,
}

#[derive(Model)]
#[model(name = "lineup.Appearance", table = "rel_appearance", scope = org, unique(org, show, speaker))]
struct Appearance {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    org: UuidRef<Team>,
    #[column(on_delete = Restrict)]
    show: Ref<Show>,
    #[column(on_delete = Restrict)]
    speaker: UuidRef<Speaker>,
    active: bool,
    slot: Option<i64>,
}

#[derive(Model)]
#[model(name = "lineup.Review", table = "rel_review", scope = owner, audit = Required)]
struct Review {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    owner: UuidRef<Team>,
    #[column(on_delete = Restrict)]
    speaker: UuidRef<Speaker>,
}

pub(super) fn register(app: App) -> App {
    eager::register(unique::register(app.model::<Team>()))
        .model::<Show>()
        .model::<Speaker>()
        .model::<Ticket>()
        .model::<Appearance>()
        .model::<Review>()
        .model::<paths::ReviewLink>()
}

fn show(
    name: &str,
    lead: Option<UuidKey<Speaker>>,
    priority: Option<i64>,
) -> Vec<Assignment<Show>> {
    vec![
        Show::NAME.set(name.into()),
        Show::LEAD.set(lead.map(UuidRef::new)),
        Show::PRIORITY.set(priority),
        Show::OPEN.set(true),
    ]
}

fn ticket(show: Option<Key<Show>>, seat: i64, valid: bool) -> Vec<Assignment<Ticket>> {
    vec![
        Ticket::SHOW.set(show.map(Ref::new)),
        Ticket::SEAT.set(seat),
        Ticket::VALID.set(valid),
    ]
}

fn appearance(
    show: Key<Show>,
    speaker: UuidKey<Speaker>,
    active: bool,
) -> Vec<Assignment<Appearance>> {
    vec![
        Appearance::SHOW.set(Ref::new(show)),
        Appearance::SPEAKER.set(UuidRef::new(speaker)),
        Appearance::ACTIVE.set(active),
    ]
}

struct Schedule {
    team: UuidKey<Team>,
    other_team: UuidKey<Team>,
    host: UuidKey<Speaker>,
    hidden: UuidKey<Speaker>,
    ids: [Key<Show>; 4],
}

async fn seed_schedule(
    tx: &mut Transaction,
    shows: &QuerySet<Show>,
    speakers: &QuerySet<Speaker>,
) -> Result<Schedule> {
    let projected = shows.project((Show::ID, Show::NAME));
    let names = speakers.project(Speaker::NAME);
    let a = tx.insert(vec![Team::NAME.set("A".into())]).await?.id;
    let b = tx.insert(vec![Team::NAME.set("B".into())]).await?.id;
    named::without_scope(tx, shows).await?;
    assert!(matches!(
        nuages::data::assert_queries(0, tx.count(&Team::filter(|t| t.shows.exists()))).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.join_page(projected, Show::LEAD, names, 1, 3).await,
        Err(Error::Forbidden)
    ));
    // A required nested scope is checked even when no parent keys are supplied.
    let teams = QuerySet::<Team>::new(Filter::all());
    assert!(matches!(
        tx.prefetch(&teams, &[], Show::TEAM, projected).await,
        Err(Error::Forbidden)
    ));
    tx.scope(a)?;

    let person = |name: Option<&str>, listed| {
        vec![
            Speaker::NAME.set(name.map(str::to_owned)),
            Speaker::LISTED.set(listed),
        ]
    };
    let host = tx.insert(person(Some("Kim"), true)).await?.id;
    let guest = tx.insert(person(None, true)).await?.id;
    let hidden = tx.insert(person(Some("Draft"), false)).await?.id;
    let first = tx.insert(show("Opening", Some(host), Some(1))).await?.id;
    let second = tx.insert(show("Preview", Some(hidden), Some(1))).await?.id;
    let third = tx.insert(show("Workshop", None, Some(2))).await?.id;
    let last = tx.insert(show("Closing", Some(guest), None)).await?.id;
    tx.insert_many(vec![
        ticket(Some(first), 1, true),
        ticket(Some(first), 2, false),
        ticket(Some(first), 3, true),
        ticket(Some(second), 4, true),
        ticket(None, 5, true),
        ticket(Some(last), 6, true),
    ])
    .await?;
    tx.insert_many(vec![
        {
            let mut opener = appearance(first, guest, true);
            opener.push(Appearance::SLOT.set(Some(1)));
            opener
        },
        appearance(first, host, true),
        appearance(first, hidden, true),
        appearance(second, host, false),
        appearance(last, host, true),
    ])
    .await?;

    Ok(Schedule {
        team: a,
        other_team: b,
        host,
        hidden,
        ids: [first, second, third, last],
    })
}

async fn explicit_reads(
    tx: &mut Transaction,
    schedule: &Schedule,
    shows: &QuerySet<Show>,
    speakers: &QuerySet<Speaker>,
    lineup: &QuerySet<Appearance>,
    tickets: &QuerySet<Ticket>,
) -> Result<()> {
    let [first, second, third, last] = schedule.ids;
    let (host, hidden) = (schedule.host, schedule.hidden);
    let projected = shows.project((Show::ID, Show::NAME));
    let names = speakers.project(Speaker::NAME);
    let page = tx.join_page(projected, Show::LEAD, names, 1, 3).await?;
    assert!(page.has_next);
    assert_eq!(
        page.items,
        [
            ((first, "Opening".to_owned()), Some(Some("Kim".to_owned()))),
            ((second, "Preview".to_owned()), None),
            ((third, "Workshop".to_owned()), None),
        ]
    );
    let end = tx.join_page(projected, Show::LEAD, names, 2, 3).await?;
    assert!(!end.has_next);
    assert_eq!(end.items, [((last, "Closing".to_owned()), Some(None))]);
    let ids: Vec<_> = page.items.iter().map(|((id, _), _)| *id).collect();
    assert_eq!(shows.project(Show::ID).page(tx, 1, 3).await?.items, ids);
    let references = shows.project(Show::LEAD).page(tx, 1, 3).await?;
    assert_eq!(
        references.items,
        [Some(UuidRef::new(host)), Some(UuidRef::new(hidden)), None]
    );

    let seats = tx
        .prefetch(shows, &ids, Ticket::SHOW, tickets.project(Ticket::SEAT))
        .await?;
    assert_eq!(seats[&first], [3, 1]);
    assert_eq!(seats[&second], [4]);
    assert_eq!(seats.len(), 2);
    let acts = tx
        .prefetch_through(
            shows,
            &ids,
            lineup,
            Appearance::SHOW,
            Appearance::SPEAKER,
            names,
        )
        .await?;
    assert_eq!(acts[&first], [Some("Kim".to_owned()), None]);
    assert_eq!(acts.len(), 1);
    let by_slot = lineup.clone().order_by_expr(Appearance::SLOT.asc());
    let ordered = tx
        .prefetch_through(
            shows,
            &ids,
            &by_slot,
            Appearance::SHOW,
            Appearance::SPEAKER,
            names,
        )
        .await?;
    assert_eq!(ordered[&first], [None, Some("Kim".to_owned())]);
    assert_eq!(tx.count(shows).await?, 4);

    // Reverse direction uses a UUID parent and an integer through model.
    // Only shows that still have an admitted ticket qualify.
    let reserved = shows
        .clone()
        .filter_expr(Filter::related(Ticket::SHOW, Ticket::VALID.eq(true)));
    let by_speaker = tx
        .prefetch_through(
            speakers,
            &[host, hidden, host],
            lineup,
            Appearance::SPEAKER,
            Appearance::SHOW,
            reserved.project(Show::ID),
        )
        .await?;
    assert_eq!(by_speaker.len(), 1);
    assert_eq!(by_speaker[&host], [first, last]);

    // A list of previously visible IDs is not authority to read the related rows.
    tx.update(shows, first, None, vec![Show::OPEN.set(false)])
        .await?;
    let remaining = tx
        .prefetch(shows, &ids, Ticket::SHOW, tickets.project(Ticket::SEAT))
        .await?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[&second], [4]);
    let left = tx
        .join_page(
            tickets.project(Ticket::SEAT),
            Ticket::SHOW,
            shows.project(Show::ID),
            1,
            10,
        )
        .await?;
    assert_eq!(
        left.items,
        [
            (6, Some(last)),
            (5, None),
            (4, Some(second)),
            (3, None),
            (1, None)
        ]
    );

    // A protected model cannot be used as a target or an indirect probe.
    assert!(matches!(
        speakers.project(Speaker::NOTES).page(tx, 1, 2).await,
        Err(Error::Forbidden)
    ));
    let forged = Column::<Speaker, bool>::__new(Speaker::NAME.field());
    assert!(matches!(
        speakers.project(forged).page(tx, 1, 2).await,
        Err(Error::Invalid(_))
    ));
    let reviews = QuerySet::<Review>::new(Filter::all());
    assert!(matches!(
        tx.prefetch(
            speakers,
            &[host],
            Review::SPEAKER,
            reviews.project(Review::ID)
        )
        .await,
        Err(Error::Forbidden)
    ));
    let probe = QuerySet::<Speaker>::new(
        Filter::all().or(!Filter::related(Review::SPEAKER, Filter::all())),
    );
    assert!(matches!(
        tx.join_page(projected, Show::LEAD, probe.project(Speaker::ID), 1, 1)
            .await,
        Err(Error::Forbidden)
    ));
    let indirect = lineup
        .project(Appearance::SLOT)
        .select_related(Appearance::SPEAKER, probe.project(Speaker::ID))?;
    assert!(matches!(
        nuages::data::assert_queries(0, tx.prefetch(shows, &[], Appearance::SHOW, indirect)).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.prefetch_through(
            &probe,
            &[],
            lineup,
            Appearance::SPEAKER,
            Appearance::SHOW,
            projected
        )
        .await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

pub(super) async fn exercise(app: &Application, _root: &Path) -> Result<()> {
    Box::pin(unique::exercise(app)).await?;
    let shows = QuerySet::new(Show::OPEN.eq(true)).order_by_expr(Show::PRIORITY.asc());
    let speakers = QuerySet::new(Speaker::LISTED.eq(true)).order_by_expr(Speaker::NAME.asc());
    let lineup = QuerySet::new(Appearance::ACTIVE.eq(true));
    let tickets = QuerySet::new(Ticket::VALID.eq(true)).order_by_expr(Ticket::SEAT.desc());
    let projected = shows.project((Show::ID, Show::NAME));
    let names = speakers.project(Speaker::NAME);
    let mut tx = app.transaction().await?;
    let schedule = seed_schedule(&mut tx, &shows, &speakers).await?;
    let [first, second, ..] = schedule.ids;
    paths::exercise(&mut tx, &schedule).await?;
    eager::staff(&mut tx).await?;
    named::program(&mut tx, &shows, schedule.ids).await?;
    eager::program(&mut tx, &shows, &speakers, &lineup, &tickets, schedule.ids).await?;

    explicit_reads(&mut tx, &schedule, &shows, &speakers, &lineup, &tickets).await?;
    tx.commit().await?;

    let mut snapshot = app.snapshot().await?;
    snapshot.scope(schedule.team)?;
    let escaped = snapshot
        .run(async {
            paths::values().await?;
            loaded::exercise(&schedule).await?;
            deferred::exercise().await
        })
        .await?;
    deferred::invalidation(app, &schedule, escaped).await?;

    let mut tx = app.transaction().await?;
    tx.scope(schedule.other_team)?;
    let local = tx.insert(show("Team B", None, None)).await?.id;
    tx.insert(ticket(Some(local), 7, true)).await?;
    let child = tx
        .prefetch(
            &shows,
            &[second, local],
            Ticket::SHOW,
            tickets.project(Ticket::SEAT),
        )
        .await?;
    assert_eq!(child.len(), 1);
    assert_eq!(child[&local], [7]);
    assert_eq!(
        tx.join_page(projected, Show::LEAD, names, 1, 3)
            .await?
            .items,
        [((local, "Team B".to_owned()), None)]
    );
    tx.commit().await?;

    annotations::exercise(app, &schedule).await?;
    let mut tx = app.transaction().await?;
    tx.scope(schedule.team)?;
    check_batches(&mut tx, schedule.host).await?;
    // The revocation case closed the first show. Reopen it so this
    // separate cardinality check really sees two in-scope matches.
    tx.update(&Show::query(), first, None, vec![Show::OPEN.set(true)])
        .await?;
    tx.run(async {
        loaded::batches().await?;
        deferred::batches().await?;
        named::selected(first, second, local).await
    })
    .await
}

// SQLite emits query events on its worker thread. Count only this fixture's
// queries, without storing statements or parameters from concurrent tests.
static CALLS: AtomicUsize = AtomicUsize::new(0);
#[derive(Default)]
struct Observe {
    offers: bool,
    returned: u64,
}
impl tracing::field::Visit for Observe {
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "rows_returned" {
            self.returned = value;
        }
    }
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() != "db.statement" {
            return;
        }
        self.offers = value.contains("list_offer");
        super::nested_reads::observe(value);
        super::through::observe(value);
        if ["rel_show", "rel_speaker", "rel_ticket", "rel_appearance"]
            .iter()
            .any(|table| value.contains(*table))
        {
            CALLS.fetch_add(1, Ordering::Relaxed);
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

struct Queries;
impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Queries {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            let mut event_data = Observe::default();
            event.record(&mut event_data);
            if event_data.offers {
                super::listing::observe(event_data.returned);
            }
        }
    }
}

async fn check_batches(tx: &mut Transaction, host: UuidKey<Speaker>) -> Result<()> {
    const N: usize = 905;
    tx.insert_many((0..N).map(|_| show("Series", Some(host), None)).collect())
        .await?;
    let shows = QuerySet::new(Show::NAME.eq("Series"));
    let ids = tx.keys(&shows).await?;
    assert_eq!(ids.len(), N);
    tx.insert_many(
        ids.iter()
            .enumerate()
            .map(|(i, id)| ticket(Some(*id), i as i64, true))
            .collect(),
    )
    .await?;
    tx.insert_many(ids.iter().map(|id| appearance(*id, host, true)).collect())
        .await?;
    // A large user filter is independent of the parent key batch size.
    let tickets = QuerySet::new(Ticket::SEAT.is_in(0..N as i64));
    let speakers = QuerySet::new(Speaker::LISTED.eq(true));
    let links = QuerySet::new(Appearance::ACTIVE.eq(true));
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Queries))
        .map_err(|_| Error::Internal)?;
    let mut counts = Vec::new();
    let mut eager_counts = Vec::new();
    for size in [1, 20, N] {
        CALLS.store(0, Ordering::Relaxed);
        let page = tx
            .join_page(
                shows.project(Show::ID),
                Show::LEAD,
                speakers.project(Speaker::ID),
                1,
                size as u32,
            )
            .await?;
        assert_eq!(page.has_next, size < N);
        let keys = &ids[..size];
        assert_eq!(page.items.len(), size);
        let seats = tx
            .prefetch(&shows, keys, Ticket::SHOW, tickets.project(Ticket::SEAT))
            .await?;
        let names = tx
            .prefetch_through(
                &shows,
                keys,
                &links,
                Appearance::SHOW,
                Appearance::SPEAKER,
                speakers.project(Speaker::NAME),
            )
            .await?;
        counts.push(CALLS.load(Ordering::Relaxed));
        CALLS.store(0, Ordering::Relaxed);
        let loaded = shows
            .project(Show::ID)
            .select_related(Show::LEAD, speakers.project(Speaker::ID))?
            .load_page(tx, 1, size as u32)
            .await?
            .prefetch(Ticket::SHOW, tickets.project(Ticket::SEAT))
            .await?
            .prefetch_through(
                &links,
                Appearance::SHOW,
                Appearance::SPEAKER,
                speakers.project(Speaker::NAME),
            )
            .await?
            .into_page();
        eager_counts.push(CALLS.load(Ordering::Relaxed));

        let joined = links
            .project(Appearance::ACTIVE)
            .select_related(Appearance::SPEAKER, speakers.project(Speaker::NAME))?;
        let (schedule, stats) =
            nuages::data::measure_queries(tx.prefetch(&shows, keys, Appearance::SHOW, joined))
                .await;
        let schedule = schedule?;
        assert_eq!(stats.statements, if size == N { 2 } else { 1 });
        assert_eq!(stats.rows_returned, size as u64);
        assert_eq!(loaded.items.len(), size);
        assert_eq!(loaded.has_next, page.has_next);
        for (i, id) in keys.iter().enumerate() {
            assert_eq!(page.items[i], (*id, Some(host)));
            let ((show, seats_for_show), names_for_show) = &loaded.items[i];
            assert_eq!(show, &page.items[i]);
            assert_eq!(seats_for_show, &seats[id]);
            assert_eq!(names_for_show, &names[id]);
            assert_eq!(schedule[id], [(true, Some(Some("Kim".to_owned())))]);
            assert_eq!(seats[id], [i as i64]);
            assert_eq!(names[id], [Some("Kim".to_owned())]);
        }
    }
    assert_eq!(eager_counts, counts);
    assert!(
        counts[0] > 0 && counts[1] <= counts[0] && counts[2] <= 2 * counts[0],
        "{counts:?}"
    );
    Ok(())
}
