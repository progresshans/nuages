use super::*;
use nuages::data::{assert_queries, measure_queries};

pub(super) async fn exercise(app: &Application, schedule: &Schedule) -> Result<()> {
    app.snapshot()
        .await?
        .run(async {
            let plan = Team::query().annotate(|t| t.shows.count()).limit(0);
            assert!(matches!(
                assert_queries(0, plan.all()).await,
                Err(Error::Forbidden)
            ));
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

        let first = assert_queries(1, annotated.page((1, 2))).await?;
        assert!(first.has_next);
        assert_eq!(first.items[1].0.id, preview);
        let branched = annotated.clone().filter(|s| s.id.eq(opening)).all().await?;
        assert_eq!(branched.len(), 1);
        assert_eq!(branched[0].1.0, 3);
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
        let one = Show::filter(|s| s.id.eq(opening))
            .annotate_expr(prepared)
            .all()
            .await?;
        assert_eq!(one[0].1, Some(4));

        assert_queries(0, async {
            let hidden = Show::query().annotate(|s| s.speakers.notes.count());
            assert!(matches!(hidden.limit(0).all().await, Err(Error::Forbidden)));
            let denied = Show::query().annotate(|s| s.lead.reviews.count());
            assert!(matches!(denied.all().await, Err(Error::Forbidden)));
            let indirect = Show::query().annotate(|s| s.lead.reviews.speaker.name.count());
            assert!(matches!(indirect.all().await, Err(Error::Forbidden)));
            let guarded =
                Show::query().annotate(|s| s.speakers.name.count().filter(|p| p.notes.is_null()));
            assert!(matches!(guarded.all().await, Err(Error::Forbidden)));
            let shadow = Show::query().annotate(|s| s.tickets.seat.sum().named("NaMe"));
            assert!(matches!(shadow.all().await, Err(Error::Invalid(_))));
            let duplicate = Show::query().annotate(|s| {
                (
                    s.tickets.seat.sum().named("total"),
                    s.tickets.seat.avg().named("TOTAL"),
                )
            });
            assert!(matches!(duplicate.all().await, Err(Error::Invalid(_))));
        })
        .await;
        Ok(())
    })
    .await?;
    assert_eq!(calls.get(), 1);
    Ok(())
}
