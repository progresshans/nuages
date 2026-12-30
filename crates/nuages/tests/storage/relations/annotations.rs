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
