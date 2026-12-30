use super::*;

pub(super) async fn exercise(schedule: &Schedule) -> Result<()> {
    let [first, second, third, _] = schedule.ids;
    repeated(first).await?;
    let valid = Ticket::filter(|t| t.valid).order_by(|t| t.seat);
    let previews =
        Show::prefetch(|s| s.tickets.query(valid.clone().limit(1))).with(|s| s.tickets.team);
    let (rows, stats) = measure_queries(previews.all()).await;
    let rows = rows?;
    // Each parent has its own first valid ticket. The remaining tickets were
    // excluded by the database, not discarded after decoding the batch.
    assert_eq!((stats.statements, stats.rows_returned), (2, 7));
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].id, first);
    assert_eq!(rows[0].tickets[0].seat, 3);
    assert_eq!(rows[0].tickets[0].team.id, schedule.team);
    assert_eq!(rows[1].id, second);
    assert_eq!(rows[1].tickets[0].seat, 4);
    assert!(rows[2].tickets.is_empty());
    assert_eq!(rows[3].tickets[0].seat, 6);

    let after = Show::with(|s| s.tickets.query(valid.clone().offset(1).limit(1)));
    let (rows, stats) = measure_queries(after.all()).await;
    let rows = rows?;
    assert_eq!((stats.statements, stats.rows_returned), (2, 5));
    assert_eq!(rows[0].tickets[0].seat, 1);
    assert!(rows[1..].iter().all(|s| s.tickets.is_empty()));

    // A repeated copy of the same child plan is harmless. Different
    // predicates must not silently replace the original or mutate a clone.
    let same = previews
        .clone()
        .with(|s| s.tickets.query(valid.clone().limit(1)));
    assert_eq!(assert_queries(2, same.get(first)).await?.tickets[0].seat, 3);
    let incompatible = previews
        .clone()
        .prefetch(|s| s.tickets.query(valid.limit(2)));
    assert!(matches!(
        assert_queries(0, incompatible.count()).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        assert_queries(0, incompatible.get(third)).await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(previews.get(first).await?.tickets.len(), 1);

    // Order the scoped child slice by the actual speaker's name. The two
    // unnamed shows sort last. A parent without any shows remains visible.
    let by_speaker = Show::order_by(|s| s.lead.name.asc());
    let schedule_page = Team::prefetch(|t| t.shows.query(by_speaker.clone().limit(2)));
    let groups = assert_queries(2, schedule_page.all()).await?;
    let mine = groups.iter().find(|team| team.id == schedule.team).unwrap();
    assert_eq!(
        mine.shows.iter().map(|s| s.id).collect::<Vec<_>>(),
        [second, first]
    );
    assert!(
        groups
            .iter()
            .find(|t| t.id == schedule.other_team)
            .unwrap()
            .shows
            .is_empty()
    );
    let unbounded = Team::with(|t| t.shows.query(by_speaker));
    let mine = assert_queries(2, unbounded.get(schedule.team)).await?;
    assert_eq!(mine.shows[0].id, second);
    assert_eq!(mine.shows.len(), 4);
    let private = Show::order_by(|s| s.lead.notes);
    let denied = Team::prefetch(|t| t.shows.query(private.limit(0)));
    assert!(matches!(
        assert_queries(0, denied.get(schedule.team)).await,
        Err(Error::Forbidden)
    ));

    // Identical leaf metadata does not make two different paths interchangeable.
    let tickets = Ticket::query();
    let by_team = tickets.clone().order_by(|t| t.team.name);
    let by_show = tickets.order_by(|t| t.show.team.name);
    let conflict = Show::with(|s| s.tickets.query(by_team)).prefetch(|s| s.tickets.query(by_show));
    assert!(matches!(
        assert_queries(0, conflict.get(first)).await,
        Err(Error::Invalid(_))
    ));

    let none = Show::with(|s| s.tickets.query(Ticket::query().limit(0)));
    let row = assert_queries(1, none.get(first)).await?;
    assert!(row.tickets.is_empty());

    // A configured single reference can disappear even when its stored
    // non-null FK still exists. Its filter belongs inside ON or the batch.
    let other = Team::filter(|team| team.name.eq("B"));
    let hidden = Show::with(|s| s.team.query(other.clone()));
    let row = assert_queries(1, hidden.get(first)).await?;
    assert_eq!(row.model().team.id(), schedule.team);
    assert!(row.team.is_none());
    let hidden = Show::prefetch(|s| s.team.query(other));
    let rows = assert_queries(2, hidden.all()).await?;
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|s| s.team.is_none()));

    // The parent query still selects the complete team, while its nested
    // collection sees only the configured child and that child's own slice.
    let tickets = Ticket::filter(|t| t.valid)
        .order_by(|t| t.seat.asc())
        .limit(1);
    let filtered = Team::with(|t| t.shows.query(Show::filter(|s| s.id.eq(first))))
        .prefetch(|t| t.shows.tickets.query(tickets));
    let team = assert_queries(3, filtered.get(schedule.team)).await?;
    assert_eq!(team.shows.len(), 1);
    assert_eq!(team.shows[0].tickets[0].seat, 1);
    let denied = Ticket::filter(|t| t.show.lead.reviews.exists());
    let probe = Show::with(|s| s.tickets.query(denied.limit(0)));
    assert!(matches!(
        assert_queries(0, probe.exists()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, probe.get(third)).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

async fn repeated(first: Key<Show>) -> Result<()> {
    // Independent default scopes and unconditional true filters describe
    // the same child selection. Only one child statement is needed.
    let all = Show::with(|s| s.tickets.query(Ticket::query()))
        .prefetch(|s| s.tickets.query(Ticket::query()))
        .with(|s| {
            s.tickets
                .query(Ticket::filter_expr(Filter::all()).offset(0))
        });
    assert_eq!(assert_queries(2, all.get(first)).await?.tickets.len(), 3);

    let empty = || Ticket::filter_expr(Filter::none());
    let none = Show::with(|s| (s.tickets.query(empty()), s.tickets.query(empty())));
    assert!(assert_queries(2, none.get(first)).await?.tickets.is_empty());
    let shifted = all
        .clone()
        .with(|s| s.tickets.query(Ticket::query().offset(1)));
    assert!(matches!(
        assert_queries(0, shifted.get(first)).await,
        Err(Error::Invalid("conflicting relation queries"))
    ));
    let conflict = all.with(|s| s.tickets.query(empty()));
    assert!(matches!(
        assert_queries(0, conflict.get(first)).await,
        Err(Error::Invalid("conflicting relation queries"))
    ));

    // Different bound values conflict even when both ranges happen to
    // select the same ticket in this fixture.
    let valid = |minimum: i64| Ticket::filter(|t| t.valid & t.seat.gte(minimum));
    let two = Show::with(|s| s.tickets.query(valid(2))).prefetch(|s| s.tickets.query(valid(2)));
    assert_eq!(assert_queries(2, two.get(first)).await?.tickets[0].seat, 3);
    let conflict = two.with(|s| s.tickets.query(valid(3)));
    assert!(matches!(
        assert_queries(0, conflict.get(first)).await,
        Err(Error::Invalid("conflicting relation queries"))
    ));

    // A true branch does not cancel a protected dependency under OR.
    let probe = Ticket::filter(|t| Filter::<Ticket>::all() | t.show.lead.reviews.exists());
    let denied =
        Show::with(|s| s.tickets.query(probe.clone())).prefetch(|s| s.tickets.query(probe));
    assert!(matches!(
        assert_queries(0, denied.get(first)).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}
