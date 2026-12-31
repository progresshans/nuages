mod queries;
mod views;
use super::*;
use nuages::data::{assert_queries, measure_queries};

pub(super) async fn exercise(schedule: &Schedule) -> Result<()> {
    queries::exercise(schedule).await?;
    views::exercise(schedule).await?;
    let [first, second, third, _] = schedule.ids;
    let plan = assert_queries(0, async { Ticket::with(|t| (t.show.team, t.show, t.team)) }).await;
    let tickets = assert_queries(1, plan.clone().order_by(|t| t.seat.asc()).all()).await?;
    assert_eq!(tickets.len(), 6);
    assert_eq!(tickets[0].show.as_ref().unwrap().team.name, "A");
    assert_eq!(tickets[0].team.id, schedule.team);
    assert_eq!(tickets[0].model().show.unwrap().id(), first);
    assert!(tickets[4].show.is_none());

    // Explicit prefetch wins over with regardless of order. All three tickets
    // for the opening share the same immutable target on this page.
    let batched = plan
        .prefetch(|t| t.show)
        .with(|t| t.show)
        .order_by(|t| t.seat.asc());
    let (tickets, stats) = measure_queries(batched.limit(3).all()).await;
    let tickets = tickets?;
    assert_eq!((stats.statements, stats.rows_returned), (2, 4));
    assert!(std::sync::Arc::ptr_eq(
        tickets[0].show.as_ref().unwrap(),
        tickets[2].show.as_ref().unwrap(),
    ));
    assert_eq!(tickets[0].show.as_ref().unwrap().team.name, "A");

    let program = Show::prefetch(|s| (s.tickets, s.team)).with(|s| s.tickets.team);
    assert_eq!(assert_queries(1, program.count()).await?, 4);
    assert!(assert_queries(1, program.exists()).await?);
    let (page, stats) = measure_queries(program.page((1, 2))).await;
    let page = page?;
    // Two parents + one lookahead, four tickets and one team.
    assert_eq!((stats.statements, stats.rows_returned), (3, 8));
    assert!(page.has_next);
    assert_eq!(page.items[0].id, first);
    assert_eq!(page.items[1].id, second);
    assert_eq!(page.items[0].tickets.len(), 3);
    assert_eq!(page.items[1].tickets[0].team.id, schedule.team);
    assert_queries(1, async {
        assert!(matches!(program.one().await, Err(Error::MultipleObjects)));
    })
    .await;
    let item = assert_queries(3, program.get(third)).await?;
    assert!(item.tickets.is_empty());
    let slots = assert_queries(3, program.get([third, first, first])).await?;
    assert!(slots[0].as_ref().unwrap().tickets.is_empty());
    let tickets = &slots[1].as_ref().unwrap().tickets;
    assert_eq!(tickets.len(), 3);
    assert!(std::sync::Arc::ptr_eq(
        tickets,
        &slots[2].as_ref().unwrap().tickets
    ));
    let missing = Show::with(|s| s.lead);
    assert!(matches!(
        assert_queries(0, missing.count()).await,
        Err(Error::Forbidden)
    ));

    assert!(matches!(
        assert_queries(0, missing.limit(0).all()).await,
        Err(Error::Forbidden)
    ));
    let forbidden = Speaker::prefetch(|p| p.reviews);
    assert!(matches!(
        assert_queries(0, forbidden.exists()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, forbidden.first()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, forbidden.get([])).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

pub(super) async fn batches() -> Result<()> {
    let series = Ticket::filter(|t| t.show.name.eq("Series")).prefetch(|t| t.show);
    let (rows, stats) = measure_queries(series.all()).await;
    let rows = rows?;
    assert_eq!(rows.len(), 905);
    assert_eq!((stats.statements, stats.rows_returned), (3, 1810));
    let mut ids = rows.iter().map(|r| r.id).rev().collect::<Vec<_>>();
    ids.extend([ids[0], ids[902]]);
    let (batch, stats) = measure_queries(series.get(&ids)).await;
    let batch = batch?;
    assert_eq!((stats.statements, stats.rows_returned), (4, 1810));
    for (id, record) in ids.iter().zip(&batch) {
        let row = record.as_ref().unwrap();
        assert_eq!(*id, row.id);
        assert_eq!(
            row.show.as_ref().unwrap().id,
            row.model().show.unwrap().id()
        );
    }
    assert!(
        rows.iter()
            .all(|row| { row.show.as_ref().map(|show| show.id) == row.model().show.map(Ref::id) })
    );
    Ok(())
}
