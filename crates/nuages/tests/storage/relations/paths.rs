use super::*;
use nuages::data::{ManyToMany, assert_queries, measure_queries};

pub(super) const SPEAKERS: ManyToMany<Show, Appearance, Speaker> =
    ManyToMany::new(Appearance::SHOW, Appearance::SPEAKER);

pub(super) async fn exercise(tx: &mut Transaction, schedule: &Schedule) -> Result<()> {
    let [opening, preview, workshop, closing] = schedule.ids;
    let (lineup, stats) = measure_queries(async {
        Show::filter(|s| {
            s.lead.owner.name.eq("A")
                & s.speakers.listed
                & s.tickets.any(|t| t.valid & t.seat.gte(3))
        })
    })
    .await;
    assert_eq!(stats.statements, 0);
    let (keys, stats) = measure_queries(tx.keys(&lineup)).await;
    // The preview's lead is not listed, but its panel includes a listed
    // speaker. Selecting a path never applies an unrelated projection filter.
    assert_eq!(keys?, [opening, preview, closing]);
    assert_eq!((stats.statements, stats.rows_returned), (1, 3));

    let lookup = Show::filter(|s| s.lead.belongs_to(schedule.host));
    assert_eq!(tx.keys(&lookup).await?, [opening]);
    let missing = Show::filter(|s| s.lead.is_null());
    assert_eq!(tx.keys(&missing).await?, [workshop]);
    let unnamed = Show::filter(|s| s.lead.name.is_null());
    assert_eq!(tx.keys(&unnamed).await?, [closing]);
    let unlisted = Show::exclude(|s| s.lead.listed);
    assert_eq!(tx.keys(&unlisted).await?, [preview, workshop]);

    // Opening has a valid ticket and a ticket for seat 2, but those are
    // different rows. An explicit any binds both conditions to one ticket.
    let separate = Show::filter(|s| s.tickets.valid & s.tickets.seat.eq(2));
    assert_eq!(tx.keys(&separate).await?, [opening]);
    let same = Show::filter(|s| s.tickets.any(|t| t.valid & t.seat.eq(2)));
    assert!(!tx.exists(&same).await?);
    let none = Show::filter(|s| s.tickets.none(|t| !t.valid));
    assert_eq!(tx.keys(&none).await?, [preview, workshop, closing]);
    let empty = Show::filter(|s| s.tickets.is_empty() & !s.speakers.exists());
    assert_eq!(tx.keys(&empty).await?, [workshop]);
    let busy = Show::filter(|s| s.tickets.count().gte(2) & s.speakers.count().eq(3));
    assert_eq!(assert_queries(1, tx.keys(&busy)).await?, [opening]);
    let few = Show::filter(|s| s.speakers.count().lt(1));
    assert_eq!(tx.keys(&few).await?, [workshop]);

    // Neither private fields nor protected models become observable through
    // a related predicate, even when a different OR branch would match.
    let notes = Show::filter(|s| s.open | s.speakers.any(|p| p.notes.is_null()));
    let reviews = Show::filter(|s| s.open | !s.lead.reviews.count().gte(1));
    for probe in [&notes, &reviews] {
        assert!(matches!(
            assert_queries(0, tx.count(probe)).await,
            Err(Error::Forbidden)
        ));
    }
    Ok(())
}
