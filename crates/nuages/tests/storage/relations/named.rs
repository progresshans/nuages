//! Named rows reuse the scopes, joins, batches and target order of the
//! explicit eager plans on the same fixture.
use super::*;
use nuages::data::{assert_queries, measure_queries};

projection! {
    #[derive(Debug, PartialEq)]
    Person for Speaker { name }
}

projection! {
    #[derive(Debug, PartialEq)]
    Seat for Ticket { #[from_query(display)] seat as number }
}

fn listed() -> Query<Speaker> {
    Speaker::filter(|s| s.listed)
}

fn guests() -> Query<Speaker> {
    listed().asc(|s| s.name)
}

fn lineup() -> Query<Appearance> {
    Appearance::filter(|a| a.active).asc(|a| a.slot)
}

fn valid() -> Query<Ticket> {
    Ticket::filter(|t| t.valid).desc(|t| t.seat)
}

projection! {
    Program for Show {
        name as title,
        // Declaration order does not force a collection into the parent JOIN.
        #[from_query(many = Ticket, via = show, query = valid)]
        seats: Vec<Seat>,
        #[from_query(one = Speaker, query = listed)]
        lead: Option<Person>,
        id,
        #[from_query(many = Speaker, through(Appearance, show, speaker), query = guests, links = lineup)]
        panel: Vec<Person>,
    }
}

projection! {
    Slot for Appearance {
        slot,
        #[from_query(one = Speaker, query = listed)]
        speaker: Option<Person>,
    }
}

projection! {
    Lineup for Show {
        id,
        #[from_query(many = Appearance, via = show, query = lineup)]
        appearances: Vec<Slot>,
    }
}

projection! {
    Meeting for Show {
        id,
        #[from_query(one = Speaker, query = listed)]
        lead: Option<Person>,
    }
}

projection! {
    Schedule for Speaker {
        name,
        #[from_query(many = Show, through(Appearance, speaker, show), links = lineup)]
        shows: Vec<Meeting>,
    }
}

#[queryset(Show)]
impl ShowQueries {
    fn open_shows(self) -> Self {
        self.filter(Show::OPEN.eq(true))
    }
}

pub(super) async fn selected(
    opening: Key<Show>,
    preview: Key<Show>,
    other_team: Key<Show>,
) -> Result<()> {
    // Carry a filter from before select, then compose a named query and
    // order on source columns absent from the result type.
    let programs = Show::filter(|s| {
        s.name
            .is_in(["Opening", "Preview", "Team B"].map(str::to_owned))
    })
    .select::<Program>()
    .open_shows()
    .asc(|s| s.priority)
    .then_desc(|s| s.id);
    let (ambiguous, stats) = measure_queries(programs.one()).await;
    assert!(matches!(ambiguous, Err(Error::MultipleObjects)));
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));

    // A normal first/page still loads both child sets for its chosen row.
    let first = assert_queries(3, programs.first()).await?.unwrap();
    assert_eq!(first.id, preview);
    assert_eq!(first.seats[0].number, "4");
    let page = programs.clone().clear_ordering().page(1, 1).await?;
    assert!(page.has_next);
    assert_eq!(page.items[0].id, opening);

    // Bounds are applied before the prefetch and never count child rows.
    let (subset, stats) = measure_queries(programs.clone().limit(1).offset(1).all()).await;
    let subset = subset?;
    assert_eq!(subset.len(), 1);
    assert_eq!(subset[0].id, opening);
    assert_eq!(subset[0].panel.len(), 2);
    assert_eq!(subset[0].seats[0].number, "3");
    assert_eq!((stats.statements, stats.rows_returned), (3, 5));
    assert!(
        assert_queries(1, programs.clone().limit(0).all())
            .await?
            .is_empty()
    );
    let all = assert_queries(3, programs.all()).await?;
    assert_eq!(
        all.iter().map(|p| p.id).collect::<Vec<_>>(),
        [preview, opening]
    );

    let only = programs.refine(Show::ID.eq(opening));
    let (row, stats) = measure_queries(only.one()).await;
    let row = row?;
    assert_eq!((row.id, row.panel.len(), row.seats.len()), (opening, 2, 2));
    // No preliminary count: the parent and the two child sets suffice.
    assert_eq!((stats.statements, stats.rows_returned), (3, 5));
    let missing = programs.clone().filter(Show::ID.eq(other_team));
    assert!(matches!(
        assert_queries(1, missing.one()).await,
        Err(Error::NotFound)
    ));
    let row = programs
        .filter_with(|s| s.id.eq(opening))
        .get(opening)
        .await?;
    assert_eq!(row.id, opening);
    Ok(())
}

pub(super) async fn without_scope(tx: &mut Transaction, shows: &Query<Show>) -> Result<()> {
    assert!(matches!(
        assert_queries(0, shows.page_as::<Program>(tx, 1, 3)).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

pub(super) async fn program(
    tx: &mut Transaction,
    shows: &Query<Show>,
    ids: [Key<Show>; 4],
) -> Result<()> {
    // A joined child keeps its payload even if the optional target was
    // filtered out. A real target with a NULL name remains distinguishable.
    let (lineups, stats) = measure_queries(shows.page_as::<Lineup>(tx, 1, 3)).await;
    let lineups = lineups?;
    assert_eq!((stats.statements, stats.rows_returned), (2, 7));
    assert!(lineups.has_next);
    assert_eq!(lineups.items[0].id, ids[0]);
    let acts = &lineups.items[0].appearances;
    assert_eq!(acts.len(), 3);
    assert_eq!(acts[0].slot, Some(1));
    assert_eq!(acts[0].speaker, Some(Person { name: None }));
    assert_eq!(
        acts[1].speaker.as_ref().unwrap().name.as_deref(),
        Some("Kim")
    );
    assert!(acts[2].speaker.is_none());
    assert!(lineups.items[1].appearances.is_empty());
    assert!(lineups.items[2].appearances.is_empty());

    // Also reserve aliases correctly when a link table and a joined
    // child both reference the original parent type.
    let host = Speaker::filter(|s| s.name.eq(Some("Kim".to_owned())));
    let agenda = assert_queries(2, host.page_as::<Schedule>(tx, 1, 3)).await?;
    assert_eq!(agenda.items.len(), 1);
    assert_eq!(agenda.items[0].name.as_deref(), Some("Kim"));
    let shows_for_host = &agenda.items[0].shows;
    assert_eq!(shows_for_host.len(), 2);
    assert_eq!(shows_for_host[0].id, ids[0]);
    assert_eq!(
        shows_for_host[0].lead.as_ref().unwrap().name.as_deref(),
        Some("Kim")
    );
    assert_eq!(shows_for_host[1].id, ids[3]);
    assert_eq!(shows_for_host[1].lead, Some(Person { name: None }));

    let (result, stats) = measure_queries(shows.page_as::<Program>(tx, 1, 3)).await;
    let page = result?;
    assert!(page.has_next && page.page == 1);
    // Four parents including lookahead, three available tickets, two guests.
    assert_eq!((stats.statements, stats.rows_returned), (3, 9));
    assert_eq!(
        page.items.iter().map(|r| r.id).collect::<Vec<_>>(),
        ids[..3]
    );
    let first = &page.items[0];
    assert_eq!(first.title, "Opening");
    assert_eq!(first.lead.as_ref().unwrap().name.as_deref(), Some("Kim"));
    assert_eq!(
        first
            .seats
            .iter()
            .map(|s| s.number.as_str())
            .collect::<Vec<_>>(),
        ["3", "1"]
    );
    assert_eq!(
        first.panel,
        [
            Person { name: None },
            Person {
                name: Some("Kim".into())
            }
        ]
    );
    assert!(page.items[1].lead.is_none() && page.items[1].panel.is_empty());
    assert!(page.items[2].lead.is_none() && page.items[2].seats.is_empty());
    let last = assert_queries(3, shows.page_as::<Program>(tx, 2, 3)).await?;
    assert_eq!(last.items.len(), 1);
    assert_eq!(last.items[0].id, ids[3]);
    assert_eq!(last.items[0].lead, Some(Person { name: None }));
    assert!(!last.has_next);
    let empty = assert_queries(1, shows.page_as::<Program>(tx, 3, 3)).await?;
    assert!(empty.items.is_empty() && !empty.has_next && empty.page == 3);

    #[derive(FromQuery)]
    #[from_query(Speaker)]
    struct Restricted {
        #[from_query(column = notes)]
        _note: Option<String>,
    }
    assert!(matches!(
        assert_queries(0, Speaker::query().page_as::<Restricted>(tx, 1, 5)).await,
        Err(Error::Forbidden)
    ));
    #[derive(FromQuery)]
    #[from_query(Review)]
    struct Protected {
        #[from_query(column = id)]
        _id: Key<Review>,
    }
    assert!(matches!(
        assert_queries(0, Review::query().page_as::<Protected>(tx, 1, 5)).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}
