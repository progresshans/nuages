use super::*;
use nuages::data::{assert_queries, measure_queries};

pub(super) async fn exercise(app: &Application, schedule: &Schedule) -> Result<()> {
    app.snapshot()
        .await?
        .run(async {
            let plan = Team::query().annotate(|t| t.shows.count());
            assert_queries(0, async {
                assert!(matches!(plan.count().await, Err(Error::Forbidden)));
                assert!(matches!(plan.exists().await, Err(Error::Forbidden)));
                assert!(matches!(plan.get([]).await, Err(Error::Forbidden)));
                assert!(matches!(plan.limit(0).all().await, Err(Error::Forbidden)));
            })
            .await;
            Ok(())
        })
        .await?;
    let mut tx = app.snapshot().await?;
    tx.scope(schedule.team)?;
    let [opening, preview, workshop, closing] = schedule.ids;
    let calls = std::cell::Cell::new(0);
    let annotated = Show::filter(|s| s.name.ne(""))
        .order_by(|s| s.id.asc())
        .annotate(|s| {
            calls.set(calls.get() + 1);
            (
                s.tickets.count(),
                s.speakers.count(),
                s.speakers.name.count(),
                s.tickets.seat.sum(),
                s.tickets.seat.avg(),
                s.tickets.seat.sum().filter(|t| t.valid),
            )
        });
    assert_eq!(calls.get(), 1);
    tx.run(async {
        metric_pages(schedule).await?;
        named_records(schedule).await?;
        keyed_records(schedule).await?;
        let totals = Show::annotate(|s| s.tickets.count())
            .order_by(|s| s.id.asc())
            .limit(1)
            .await?;
        assert_eq!(totals[0].1, 3);
        let (rows, stats) = measure_queries(annotated.all()).await;
        let rows = rows?;
        assert_eq!((stats.statements, stats.rows_returned), (1, 4));
        let totals: Vec<_> = rows
            .into_iter()
            .map(|(show, (tickets, speakers, named, sum, avg, valid))| {
                (
                    show.id,
                    tickets,
                    speakers,
                    named,
                    sum,
                    avg.map(|mean| (mean.sum_units(), mean.count())),
                    valid,
                )
            })
            .collect();
        assert_eq!(
            totals,
            [
                (opening, 3, 3, 2, Some(6), Some((6, 3)), Some(4)),
                (preview, 1, 1, 1, Some(4), Some((4, 1)), Some(4)),
                (workshop, 0, 0, 0, None, None, None),
                (closing, 1, 1, 1, Some(6), Some((6, 1)), Some(6)),
            ]
        );

        // Only the parent filter and organization are bound. Executing the
        // six child expressions would bind additional scope keys.
        let (count, count_stats) = measure_queries(annotated.count()).await;
        let (exists, exists_stats) = measure_queries(annotated.exists()).await;
        assert_eq!(count?, 4);
        assert!(exists?);
        for stats in [count_stats, exists_stats] {
            assert_eq!(
                (stats.statements, stats.rows_returned, stats.bind_count),
                (1, 1, 2)
            );
        }

        let latest = annotated.clone().clear_ordering().order_by(|s| s.id.desc());
        let (first, stats) = measure_queries(latest.first()).await;
        let (show, (tickets, ..)) = first?.unwrap();
        assert_eq!((show.id, tickets), (closing, 1));
        assert_eq!((stats.statements, stats.rows_returned), (1, 1));
        let (duplicate, stats) = measure_queries(annotated.one()).await;
        assert!(matches!(duplicate, Err(Error::MultipleObjects)));
        assert_eq!((stats.statements, stats.rows_returned), (1, 2));
        let (result, stats) = measure_queries(annotated.get(workshop)).await;
        let (show, (tickets, ..)) = result?;
        assert_eq!((show.id, tickets), (workshop, 0));
        assert_eq!((stats.statements, stats.rows_returned), (1, 1));

        let first = assert_queries(1, annotated.page((1, 2))).await?;
        assert!(first.has_next);
        assert_eq!(first.items[1].0.id, preview);
        let branched = annotated.clone().filter(|s| s.id.eq(opening));
        let (show, (tickets, ..)) = assert_queries(1, branched.one()).await?;
        assert_eq!((show.id, tickets), (opening, 3));
        let (missing, stats) = measure_queries(branched.get(preview)).await;
        assert!(matches!(missing, Err(Error::NotFound)));
        assert_eq!((stats.statements, stats.rows_returned), (1, 0));
        let empty = branched.filter(|s| s.id.eq(preview));
        assert!(empty.first().await?.is_none());
        assert!(matches!(empty.one().await, Err(Error::NotFound)));
        assert_eq!(empty.count().await?, 0);
        assert!(!empty.exists().await?);
        let subset = annotated.offset(2).limit(1).await?;
        assert_eq!(subset.len(), 1);
        assert_eq!(subset[0].0.id, workshop);

        // Three appearances of the same speaker across the team's shows
        // contribute one speaker. Two distinct shows have equal priorities
        // and both contribute unless the measure explicitly uses DISTINCT.
        let summary = Team::filter(|t| t.id.eq(schedule.team)).annotate(|t| {
            (
                t.shows.count(),
                t.shows.tickets.count(),
                t.shows.speakers.count(),
                t.shows.priority.sum(),
                t.shows.priority.sum().distinct(),
                t.shows.priority.avg(),
            )
        });
        let summary = assert_queries(1, summary.all()).await?;
        assert_eq!(summary.len(), 1);
        let (_, (shows, tickets, speakers, sum, distinct, mean)) = &summary[0];
        assert_eq!(
            (*shows, *tickets, *speakers, *sum, *distinct),
            (4, 5, 3, Some(4), Some(3))
        );
        let mean = mean.as_ref().unwrap();
        assert_eq!((mean.sum_units(), mean.count()), (4, 3));

        // The outer teams are not scoped, but their shows and tickets are.
        let other = Team::filter(|t| t.id.eq(schedule.other_team))
            .annotate(|t| (t.shows.count(), t.shows.tickets.seat.sum()))
            .all()
            .await?;
        assert_eq!(other[0].1, (0, None));

        let tickets = Ticket::filter(|t| t.valid);
        let prepared = tickets.related_measure(Ticket::SHOW, Ticket::SEAT.sum());
        let one = Show::query().annotate_expr(prepared);
        assert_eq!(one.get(opening).await?.1, Some(4));

        let listed = Speaker::filter(|s| s.listed);
        let team = Team::query().annotate_expr((
            listed.related_measure(Speaker::OWNER, Speaker::ID.count()),
            listed.related_first(Speaker::OWNER, Speaker::LISTED),
        ));
        assert_eq!(
            assert_queries(1, team.get(schedule.team)).await?.1,
            (2, Some(true))
        );

        assert_queries(0, async {
            let hidden = Show::query().annotate(|s| s.speakers.notes.count());
            assert!(matches!(hidden.first().await, Err(Error::Forbidden)));
            assert!(matches!(hidden.get(opening).await, Err(Error::Forbidden)));
            assert!(matches!(hidden.one().await, Err(Error::Forbidden)));
            assert!(matches!(hidden.count().await, Err(Error::Forbidden)));
            assert!(matches!(hidden.exists().await, Err(Error::Forbidden)));
            assert!(matches!(hidden.limit(0).all().await, Err(Error::Forbidden)));
            let denied = Show::query().annotate(|s| s.lead.reviews.count());
            assert!(matches!(denied.all().await, Err(Error::Forbidden)));
            let indirect = Show::query().annotate(|s| s.lead.reviews.speaker.name.count());
            assert!(matches!(indirect.all().await, Err(Error::Forbidden)));
            assert!(matches!(indirect.count().await, Err(Error::Forbidden)));
            assert!(matches!(indirect.exists().await, Err(Error::Forbidden)));
            let guarded =
                Show::query().annotate(|s| s.speakers.name.count().filter(|p| p.notes.is_null()));
            assert!(matches!(guarded.all().await, Err(Error::Forbidden)));
            assert!(matches!(guarded.exists().await, Err(Error::Forbidden)));

            let filtered = Speaker::filter(|s| s.notes.is_null());
            let metric = Team::query()
                .annotate_expr(filtered.related_measure(Speaker::OWNER, Speaker::ID.count()));
            assert!(matches!(metric.all().await, Err(Error::Forbidden)));
            assert!(matches!(metric.count().await, Err(Error::Forbidden)));
            let ordered = Speaker::order_by(|s| s.notes);
            let by_private =
                Team::query().annotate_expr(ordered.related_first(Speaker::OWNER, Speaker::LISTED));
            assert!(matches!(by_private.first().await, Err(Error::Forbidden)));
            assert!(matches!(by_private.exists().await, Err(Error::Forbidden)));

            let shadow = Show::query().annotate(|s| s.tickets.seat.sum().named("NaMe"));
            assert!(matches!(shadow.all().await, Err(Error::Invalid(_))));
            assert!(matches!(shadow.count().await, Err(Error::Invalid(_))));
            let duplicate = Show::query().annotate(|s| {
                (
                    s.tickets.seat.sum().named("total"),
                    s.tickets.seat.avg().named("TOTAL"),
                )
            });
            assert!(matches!(duplicate.all().await, Err(Error::Invalid(_))));
            assert!(matches!(duplicate.exists().await, Err(Error::Invalid(_))));
        })
        .await;
        Ok(())
    })
    .await?;
    assert_eq!(calls.get(), 1);
    Ok(())
}

async fn metric_pages(schedule: &Schedule) -> Result<()> {
    let [opening, preview, workshop, closing] = schedule.ids;
    let base = Show::annotate(|s| {
        (
            s.tickets.count(),
            s.speakers.count(),
            s.tickets.seat.sum().named("total"),
        )
    });
    let ranked = base
        .clone()
        .filter_metric(|(tickets, _, _)| tickets.gte(1))
        .order_by_metric(|(tickets, _, _)| (tickets, Show::NAME.asc()));
    let (rows, stats) = measure_queries(ranked.all()).await;
    let rows = rows?;
    // Parent scope, two ticket reductions, scoped through + speaker,
    // and the threshold. Reusing the count does not repeat its binds.
    assert_eq!(
        (stats.statements, stats.rows_returned, stats.bind_count),
        (1, 3, 6)
    );
    assert_eq!(
        rows.iter().map(|(s, _)| s.id).collect::<Vec<_>>(),
        [opening, closing, preview]
    );
    assert_eq!(rows[0].1, (3, 3, Some(6)));
    assert_eq!(ranked.page((2, 2)).await?.items[0].0.id, preview);
    assert_eq!(ranked.clone().limit(1).await?[0].0.id, opening);
    assert_eq!(
        ranked
            .clone()
            .order_by(|s| s.name.asc())
            .first()
            .await?
            .unwrap()
            .0
            .id,
        closing
    );
    assert!(matches!(ranked.get(workshop).await, Err(Error::NotFound)));
    assert!(matches!(ranked.one().await, Err(Error::MultipleObjects)));
    let (count, stats) = measure_queries(ranked.count()).await;
    assert_eq!((count?, stats.statements, stats.bind_count), (3, 1, 3));
    let (exists, stats) = measure_queries(ranked.exists()).await;
    assert!(exists?);
    assert_eq!((stats.statements, stats.bind_count), (1, 3));
    // A bare SUM remains numeric in SQL: "6" must never sort above "10".
    let none = base.clone().filter_metric(|(_, _, total)| total.gte(10));
    assert!(!none.exists().await?);
    assert_eq!(none.count().await?, 0);
    let empty = base.filter_metric(|(tickets, _, total)| tickets.eq(0) & total.is_null());
    let (parent, (_, _, sum)) = empty.one().await?;
    assert_eq!((parent.id, sum), (workshop, None));

    let s = Show::filter_columns();
    let alias = Show::query()
        .alias_expr((s.tickets.count(), s.tickets.seat.sum()))
        .filter_metric(|(tickets, amount)| tickets.eq(0) | amount.gt(4))
        .order_by_metric(|(_, amount)| amount.desc().nulls_first());
    let parents: Vec<Show> = assert_queries(1, alias.all()).await?;
    assert_eq!(
        parents.iter().map(|s| s.id).collect::<Vec<_>>(),
        [workshop, opening, closing]
    );

    // Even a non-returned, unused alias must be authorized.
    let hidden = Show::query()
        .alias_expr((s.tickets.count(), s.speakers.notes.count()))
        .filter_metric(|(tickets, _)| tickets.gte(1));
    assert!(matches!(
        assert_queries(0, hidden.exists()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, hidden.all()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, hidden.get([])).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

#[derive(Annotations)]
struct Programme {
    #[source]
    show: Show,
    #[count(tickets)]
    ticket_count: i64,
    #[count(speakers)]
    speaker_count: i64,
    #[sum(tickets.seat)]
    seat_total: Option<i64>,
    #[measure(tickets.seat.sum().filter(|t| t.valid))]
    valid_total: Option<i64>,
}

#[derive(Annotations)]
struct FullSpeaker {
    #[source]
    speaker: Speaker,
    // This result is intentionally rejected before decoding.
    #[allow(dead_code)]
    #[count(owner.shows)]
    appearances: i64,
}

#[derive(Annotations)]
struct Shadow {
    #[source]
    show: Show,
    // Deliberate collision with a parent column.
    #[allow(dead_code)]
    #[count(tickets)]
    name: i64,
}

async fn named_records(schedule: &Schedule) -> Result<()> {
    let [opening, preview, workshop, closing] = schedule.ids;
    let source = Show::annotate_as::<Programme>();
    let ranked = source
        .clone()
        .filter(|s| s.ticket_count.gte(1) & s.seat_total.is_not_null())
        .order_by(|s| (s.ticket_count, s.name.asc()));
    let rows: Vec<Programme> = assert_queries(1, ranked.clone().limit(2)).await?;
    assert_eq!(
        (rows[0].id, rows[0].name.as_str(), rows[1].id),
        (opening, "Opening", closing)
    );
    assert_eq!(
        (
            rows[0].ticket_count,
            rows[0].speaker_count,
            rows[0].seat_total,
            rows[0].valid_total
        ),
        (3, 3, Some(6), Some(4))
    );
    assert_eq!(ranked.page((2, 2)).await?.items[0].show.id, preview);
    assert_eq!(ranked.count().await?, 3);
    // The revocation exercise already closed Opening. Verify its omission
    // on a separate branch, without changing the original ordered page.
    let open = ranked.clone().filter(|s| s.open);
    assert_eq!(open.count().await?, 2);
    assert_eq!(open.first().await?.unwrap().id, closing);
    assert!(matches!(open.get(opening).await, Err(Error::NotFound)));
    assert!(matches!(ranked.get(workshop).await, Err(Error::NotFound)));
    let absent = source.filter(|s| s.ticket_count.eq(0)).one().await?;
    assert_eq!((absent.id, absent.seat_total), (workshop, None));

    let aliases = Show::filter(|s| s.id.ne(preview))
        .alias::<Programme>()
        .filter(|s| s.ticket_count.gte(1))
        .order_by(|s| s.valid_total);
    let (rows, stats) = measure_queries(aliases.all()).await;
    let rows: Vec<Show> = rows?;
    assert_eq!(
        rows.iter().map(|s| s.id).collect::<Vec<_>>(),
        [closing, opening]
    );
    // Parent filter + scope, ticket scope + threshold, and only the
    // conditional total's scope and condition. Speaker and seat sum omitted.
    assert_eq!((stats.statements, stats.bind_count), (1, 6));
    let (count, stats) = measure_queries(aliases.count()).await;
    assert_eq!((count?, stats.bind_count), (2, 4));
    let keys = [opening, preview, closing, workshop, opening];
    let (positions, stats) = measure_queries(aliases.get(&keys)).await;
    assert_eq!(
        positions?
            .into_iter()
            .map(|s| s.map(|s| s.id))
            .collect::<Vec<_>>(),
        [Some(opening), None, Some(closing), None, Some(opening)]
    );
    // Four distinct keys + the count query's four parameters. In particular
    // the selected ordering's conditional SUM does not run on a key lookup.
    assert_eq!(
        (stats.statements, stats.bind_count, stats.rows_returned),
        (1, 8, 2)
    );

    assert_queries(0, async {
        let shadow = Show::annotate_as::<Shadow>();
        assert!(matches!(shadow.count().await, Err(Error::Invalid(_))));
        assert!(matches!(shadow.get([]).await, Err(Error::Invalid(_))));
        assert!(matches!(shadow.first().await, Err(Error::Invalid(_))));
        // The parent itself has a private field which the result would
        // expose via Deref, even though the measure uses a public path.
        let hidden = Speaker::annotate_as::<FullSpeaker>();
        assert!(matches!(hidden.all().await, Err(Error::Forbidden)));
        assert!(matches!(
            hidden.get([schedule.host]).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(hidden.exists().await, Err(Error::Forbidden)));
        assert!(matches!(
            Speaker::alias::<FullSpeaker>().count().await,
            Err(Error::Forbidden)
        ));
    })
    .await;
    Ok(())
}

async fn keyed_records(schedule: &Schedule) -> Result<()> {
    let [opening, preview, workshop, closing] = schedule.ids;
    let ranked = Show::annotate_as::<Programme>()
        .filter(|s| s.ticket_count.gte(1) & s.valid_total.is_not_null())
        .order_by(|s| (s.ticket_count, s.name.asc()));
    assert!(assert_queries(0, ranked.get([])).await?.is_empty());
    let keys = vec![preview, workshop, Key::new(99_999)?, opening, preview];
    let (rows, stats) = measure_queries(ranked.get(&keys)).await;
    let mut rows: Vec<Option<Programme>> = rows?;
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));
    assert!(rows[1].is_none() && rows[2].is_none());
    rows[0].as_mut().unwrap().show.name.clear();
    assert_eq!(rows[4].as_ref().unwrap().name, "Preview");
    let first = rows[3].as_ref().unwrap();
    assert_eq!(
        (
            first.id,
            first.ticket_count,
            first.seat_total,
            first.valid_total
        ),
        (opening, 3, Some(6), Some(4))
    );
    // Neither a missing relation nor a NULL measure means a missing parent.
    let unnamed = Show::filter(|s| s.lead.name.is_null()).annotate(|s| s.tickets.seat.sum());
    let keys = [closing, opening, workshop];
    let slots = assert_queries(1, unnamed.get(keys.as_slice())).await?;
    assert_eq!(slots[0].as_ref().unwrap().1, Some(6));
    assert!(slots[1].is_none());
    assert_eq!(slots[2].as_ref().unwrap().1, None);

    let teams = Team::query().annotate(|t| t.shows.count());
    let repeated = assert_queries(1, teams.get(vec![schedule.team; 2])).await?;
    assert_eq!(repeated[1].as_ref().unwrap().1, 4);

    // Cross the ordinary 900-parameter group. A repeated ID in the last
    // slot must still be fetched just once, in the first statement.
    let mut keys = vec![closing];
    for n in 100_000..100_900 {
        keys.push(Key::new(n)?);
    }
    keys.extend([opening, closing]);
    let (items, stats) = measure_queries(ranked.get_many(&keys)).await;
    let items = items?;
    assert_eq!((stats.statements, stats.rows_returned), (2, 2));
    assert!(items[1..901].iter().all(Option::is_none));
    for (index, key) in [(0, closing), (901, opening), (902, closing)] {
        assert_eq!(items[index].as_ref().unwrap().id, key);
    }
    Ok(())
}
