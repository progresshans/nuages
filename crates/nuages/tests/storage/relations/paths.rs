use super::*;
use nuages::data::{ManyToMany, assert_queries, measure_queries};

pub(super) const SPEAKERS: ManyToMany<Show, Appearance, Speaker> =
    ManyToMany::new(Appearance::SHOW, Appearance::SPEAKER);

#[derive(Model)]
#[model(name = "lineup.ReviewLink", table = "rel_review_link", scope = owner)]
pub(super) struct ReviewLink {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    owner: UuidRef<Team>,
    #[column(on_delete = Restrict)]
    review: Option<Ref<Review>>,
}

pub(super) async fn values() -> Result<()> {
    // Two optional steps, followed by a required step. A missing FK must
    // keep the ticket, while an existing speaker may have a NULL name.
    let passes = Ticket::filter(|t| t.valid)
        .order_by(|t| t.seat.asc())
        .values(|t| {
            (
                t.seat,
                t.show.name,
                t.show.lead.name,
                t.show.lead.owner.name,
                t.show.lead.listed,
            )
        });
    let (rows, stats) = measure_queries(passes.all()).await;
    let rows = rows?;
    assert_eq!((stats.statements, stats.rows_returned), (1, 5));
    // The predicate and the three scoped models each bind once, even
    // though several selected fields share the Show and Speaker aliases.
    assert_eq!(stats.bind_count, 4);
    assert_eq!(
        rows[0],
        (
            1,
            Some("Opening".into()),
            Some("Kim".into()),
            Some("A".into()),
            Some(true)
        )
    );
    assert_eq!(
        rows[2],
        (
            4,
            Some("Preview".into()),
            Some("Draft".into()),
            Some("A".into()),
            Some(false)
        )
    );
    assert_eq!(rows[3], (5, None, None, None, None));
    assert_eq!(
        rows[4],
        (
            6,
            Some("Closing".into()),
            None,
            Some("A".into()),
            Some(true)
        )
    );
    assert_eq!(passes.first().await?.as_ref(), rows.first());
    assert!(matches!(passes.one().await, Err(Error::MultipleObjects)));
    let key = CursorKey::generate()?;
    let first = assert_queries(1, passes.cursor_page(&key, (None, 2))).await?;
    assert_eq!(first.items, rows[..2]);
    let second = passes.cursor_page(&key, (first.next.as_deref(), 2)).await?;
    assert_eq!(second.items, rows[2..4]);
    assert_eq!(passes.page((2, 2)).await?.items, rows[2..4]);
    assert_eq!(passes.offset(2).limit(1).await?, rows[2..3]);

    let names = Ticket::values(|t| t.show.lead.name).distinct();
    assert_eq!(names.count().await?, 3);
    assert_eq!(
        names.all().await?,
        [Some("Draft".into()), Some("Kim".into()), None]
    );
    let required: Vec<String> = Appearance::values(|a| a.show.name).all().await?;
    assert_eq!(required.len(), 5);
    let keys: Vec<Option<Ref<Show>>> = Ticket::values(|t| t.show).all().await?;
    assert_eq!(keys.iter().filter(|key| key.is_none()).count(), 1);

    let hidden = Ticket::values(|t| t.show.lead.notes);
    assert!(matches!(
        assert_queries(0, hidden.count()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, hidden.exists()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, hidden.limit(0)).await,
        Err(Error::Forbidden)
    ));
    // A protected intermediate target must fail before an empty table
    // or a zero-row request can turn the same path into an existence probe.
    let protected = ReviewLink::values(|link| link.review.speaker.name);
    assert!(matches!(
        assert_queries(0, protected.first()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, protected.cursor_page(&key, (None, 1))).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, protected.exists()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, protected.limit(0)).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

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
