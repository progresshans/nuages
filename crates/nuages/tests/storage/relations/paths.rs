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
    ordered().await?;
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
    // Include a false ticket, a missing relation and a present NULL leaf.
    // All three scoped aliases must be shared by the whole UUID batch.
    let ids = Ticket::order_by(|t| t.seat.asc())
        .values(|t| t.id)
        .all()
        .await?;
    let (batch, stats) =
        measure_queries(passes.get([ids[5], ids[1], ids[4], ids[0], ids[5]])).await;
    let batch = batch?;
    assert_eq!(
        batch.iter().map(Option::as_ref).collect::<Vec<_>>(),
        [
            Some(&rows[4]),
            None,
            Some(&rows[3]),
            Some(&rows[0]),
            Some(&rows[4])
        ]
    );
    assert_eq!(
        (stats.statements, stats.rows_returned, stats.bind_count),
        (1, 3, 8)
    );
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
        assert_queries(0, protected.get([])).await,
        Err(Error::Forbidden)
    ));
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

async fn ordered() -> Result<()> {
    let sorted = Ticket::order_by(|t| (t.show.lead.name.asc(), t.seat));
    let tickets = assert_queries(1, sorted.all()).await?;
    let seats = tickets.iter().map(|t| t.seat).collect::<Vec<_>>();
    assert_eq!(seats, [4, 3, 2, 1, 6, 5]);
    assert_eq!(sorted.first().await?.unwrap().seat, 4);
    assert!(matches!(
        assert_queries(0, sorted.cursor_page(&CursorKey::new([9; 32]), (None, 2))).await,
        Err(Error::Invalid(_))
    ));

    // Reuse both aliases already selected by values instead of looking up
    // the same show and speaker again for ORDER BY.
    let selected = sorted.values(|t| (t.seat, t.show.lead.name));
    let (pairs, stats) = measure_queries(selected.all()).await;
    assert_eq!(pairs?.iter().map(|p| p.0).collect::<Vec<_>>(), seats);
    assert_eq!((stats.statements, stats.bind_count), (1, 3));
    let loaded = Ticket::with(|t| t.show).order_by(|t| (t.show.name.asc(), t.seat.asc()));
    let (rows, stats) = measure_queries(loaded.all()).await;
    assert_eq!(
        rows?.iter().map(|t| t.seat).collect::<Vec<_>>(),
        [6, 1, 2, 3, 4, 5]
    );
    assert_eq!((stats.statements, stats.bind_count), (1, 2));

    let names = Ticket::values(|t| t.show.lead.name)
        .order_by(|t| t.show.lead.name.desc().nulls_first())
        .distinct();
    assert_eq!(
        names.all().await?,
        [None, Some("Kim".into()), Some("Draft".into())]
    );
    assert_eq!(names.count().await?, 3);
    // Both columns are named "name", but these are different paths.
    let unrelated = Ticket::values(|t| t.show.name)
        .distinct()
        .order_by(|t| t.show.lead.name);
    assert!(matches!(
        assert_queries(0, unrelated.count()).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        assert_queries(0, unrelated.all()).await,
        Err(Error::Invalid(_))
    ));
    // Counts and probes omit ORDER BY but still reject unsortable paths.
    let document = Ticket::order_by(|t| t.show.lead.profile);
    assert!(matches!(
        assert_queries(0, document.count()).await,
        Err(Error::Invalid("JSON document ordering"))
    ));
    assert!(matches!(
        assert_queries(0, document.exists()).await,
        Err(Error::Invalid("JSON document ordering"))
    ));
    assert!(matches!(
        assert_queries(0, document.all()).await,
        Err(Error::Invalid("JSON document ordering"))
    ));
    let protected = ReviewLink::order_by(|r| r.review.speaker.name);
    assert!(matches!(
        assert_queries(0, protected.exists()).await,
        Err(Error::Forbidden)
    ));
    let hidden = Ticket::order_by(|t| (t.id, t.show.lead.notes));
    assert!(matches!(
        assert_queries(0, hidden.count()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, hidden.limit(0)).await,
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
    assert_eq!(tx.keys(&unnamed).await?, [workshop, closing]);
    let existing = unnamed.clone().filter(|s| s.lead.is_not_null());
    assert_eq!(tx.keys(&existing).await?, [closing]);
    let named = Show::filter(|s| s.lead.name.is_not_null());
    assert_eq!(tx.keys(&named).await?, [opening, preview]);
    assert_eq!(
        tx.keys(&Show::filter(|s| s.lead.name.eq(None))).await?,
        [workshop, closing]
    );
    // The last field is required. Only the absent intermediate can yield NULL.
    assert_eq!(
        tx.keys(&Show::filter(|s| s.lead.owner.name.is_null()))
            .await?,
        [workshop]
    );
    assert_eq!(
        tx.keys(&Show::filter(|s| s.lead.listed.is_not_null()))
            .await?,
        [opening, preview, closing]
    );
    let no_show = Ticket::filter(|t| t.show.lead.owner.name.is_null());
    assert_eq!(tx.one(&no_show).await?.seat, 5);
    let unlisted = Show::exclude(|s| s.lead.listed);
    assert_eq!(tx.keys(&unlisted).await?, [preview, workshop]);

    same_child(tx, schedule).await?;
    compatible_cursor(tx).await?;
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
    let hidden = Show::filter(|s| s.open | (s.speakers.listed & s.speakers.notes.is_null()));
    let guarded = Show::filter(|s| s.open | s.lead.reviews.speaker.name.is_null());
    for probe in [&notes, &reviews, &hidden, &guarded] {
        assert!(matches!(
            assert_queries(0, tx.count(probe)).await,
            Err(Error::Forbidden)
        ));
    }
    Ok(())
}

async fn compatible_cursor(tx: &mut Transaction) -> Result<()> {
    // A child scope and its successive local filters used to form one
    // left-associated AND. A bare to-one path was a nested reference test.
    let priority = Show::PRIORITY.eq(Some(1)) | Show::PRIORITY.is_null();
    let title = Show::NAME.ne("Workshop");
    let grouped = QuerySet::new(Filter::all().and(title.clone()).and(priority.clone()));
    let linked = QuerySet::new(Speaker::LISTED.eq(true)).referenced_by(Show::LEAD)?;
    let listed = QuerySet::new(linked).referenced_by(Ticket::SHOW)?;
    let former = Ticket::filter_expr(grouped.referenced_by(Ticket::SHOW)? & listed)
        .order_by(|t| t.seat.asc());
    let key = CursorKey::generate()?;
    let first = tx.cursor_page(&former, &key, None, 2).await?;
    assert_eq!(
        first.items.iter().map(|t| t.seat).collect::<Vec<_>>(),
        [1, 2]
    );
    let token = first.next.unwrap();

    let shows = Show::filter_expr(title).filter_expr(priority);
    let within = shows.referenced_by(Ticket::SHOW)?;
    let current =
        Ticket::filter(|t| within & t.show.lead.listed.eq(true)).order_by(|t| t.seat.asc());
    assert_eq!(tx.preview_all(&former)?, tx.preview_all(&current)?);
    let last = tx.cursor_page(&current, &key, Some(&token), 2).await?;
    // Seat 6's priority is NULL, which the child scope explicitly admits.
    assert_eq!(
        last.items.iter().map(|t| t.seat).collect::<Vec<_>>(),
        [3, 6]
    );
    assert!(last.next.is_none());
    let narrower = current.filter(|t| t.valid);
    assert!(matches!(
        tx.cursor_page(&narrower, &key, Some(&token), 2).await,
        Err(Error::Invalid("cursor"))
    ));
    Ok(())
}

async fn same_child(tx: &mut Transaction, schedule: &Schedule) -> Result<()> {
    let [opening, preview, workshop, closing] = schedule.ids;
    // Opening has valid tickets and a ticket for seat 2, but no valid
    // ticket for that seat. Reuse the filtered query inside a subquery too.
    let same = Show::filter(|s| s.tickets.valid & s.tickets.seat.eq(2));
    assert!(!assert_queries(1, tx.exists(&same)).await?);
    let any = Show::filter(|s| s.tickets.any(|t| t.valid & t.seat.eq(2)));
    assert!(!tx.exists(&any).await?);
    let split = Show::filter(|s| s.tickets.valid).filter(|s| s.tickets.seat.eq(2));
    assert_eq!(tx.keys(&split).await?, [opening]);
    let explicit = Show::filter(|s| s.tickets.any(|t| t.valid) & s.tickets.any(|t| t.seat.eq(2)));
    assert_eq!(tx.keys(&explicit).await?, [opening]);
    let deliberate = Show::filter(|s| s.tickets.valid & s.tickets.any(|t| t.seat.eq(2)));
    assert_eq!(tx.keys(&deliberate).await?, [opening]);
    let parent = Team::filter_expr(split.subquery::<Team>().related(Show::TEAM)?.exists());
    assert_eq!(tx.keys(&parent).await?, [schedule.team]);
    let absent = Team::filter_expr(same.related(Show::TEAM)?);
    assert!(!tx.exists(&absent).await?);

    let both = Show::filter(|s| s.tickets.valid & s.tickets.seat.lt(4));
    assert_eq!(tx.keys(&both).await?, [opening]);
    let excluded = Show::exclude(|s| s.tickets.valid & s.tickets.seat.eq(2));
    assert_eq!(tx.keys(&excluded).await?, schedule.ids);
    let negated = Show::filter(|s| s.tickets.valid & !s.tickets.seat.eq(2));
    assert_eq!(tx.keys(&negated).await?, [preview, closing]);
    // Closing has a valid ticket for seat 6 but its priority is NULL.
    // Negating UNKNOWN still yields UNKNOWN. Exclusion keeps non-matches.
    let local_null =
        Show::filter(|s| !(s.priority.eq(Some(1)) & s.tickets.valid & s.tickets.seat.eq(6)));
    assert_eq!(tx.keys(&local_null).await?, [opening, preview, workshop]);
    let excluded_null =
        Show::exclude(|s| s.priority.eq(Some(1)) & s.tickets.valid & s.tickets.seat.eq(6));
    assert_eq!(tx.keys(&excluded_null).await?, schedule.ids);
    let mixed_null =
        Show::filter(|s| !((s.priority.eq(Some(1)) | s.tickets.seat.eq(2)) & s.tickets.valid));
    assert_eq!(tx.keys(&mixed_null).await?, [workshop]);
    // Mixed OR must share the ticket when the other arm fails. A parent
    // with no ticket can still qualify on its own fields.
    let mixed = Show::filter(|s| s.tickets.valid & (s.tickets.seat.eq(2) | s.name.eq("Closing")));
    assert_eq!(tx.keys(&mixed).await?, [closing]);
    let optional =
        Show::filter(|s| s.name.eq("Workshop") | (s.tickets.valid & s.tickets.seat.lt(4)));
    assert_eq!(tx.keys(&optional).await?, [opening, workshop]);

    // Bind both edges of the through relationship. Draft is not listed,
    // even though the same show also has a listed speaker.
    let panel = Show::filter(|s| s.speakers.name.eq("Draft") & s.speakers.listed);
    assert!(!tx.exists(&panel).await?);
    let unnamed = Show::filter(|s| s.speakers.name.is_null() & s.speakers.listed);
    assert_eq!(tx.keys(&unnamed).await?, [opening]);
    let no_ticket = Show::filter(|s| s.tickets.seat.is_null());
    assert_eq!(tx.keys(&no_ticket).await?, [workshop]);
    let nested = Team::filter(|t| t.shows.name.eq("Preview") & t.shows.tickets.seat.eq(2));
    assert!(!tx.exists(&nested).await?);
    let deeper = Team::filter(|t| t.shows.tickets.valid & t.shows.tickets.seat.eq(2));
    assert!(!tx.exists(&deeper).await?);
    // A synthetic NULL row from a different OR arm isn't an actual show
    // with zero tickets. The empty second team does not qualify.
    let actual = Team::filter(|t| t.shows.lead.name.is_null() & t.shows.tickets.count().eq(0));
    assert_eq!(tx.keys(&actual).await?, [schedule.team]);
    Ok(())
}
