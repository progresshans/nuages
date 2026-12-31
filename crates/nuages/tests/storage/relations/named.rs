//! Named rows reuse the scopes, joins, batches and target order of the
//! explicit eager plans on the same fixture.
mod cardinality;
use super::*;
use nuages::data::{ManyToMany, assert_queries, measure_queries};

projection! {
    #[derive(Debug, PartialEq)]
    Person for Speaker { name }
}

projection! {
    #[derive(Debug, PartialEq)]
    Seat for Ticket { #[from_query(display)] seat as number }
}

fn listed() -> QuerySet<Speaker> {
    Speaker::filter(|s| s.listed)
}

fn guests() -> QuerySet<Speaker> {
    listed().order_by(|s| s.name.asc())
}

fn lineup() -> QuerySet<Appearance> {
    Appearance::filter(|a| a.active).order_by(|a| a.slot.asc())
}

fn valid() -> QuerySet<Ticket> {
    Ticket::filter(|t| t.valid).order_by(|t| t.seat)
}

projection! {
    Program for Show {
        name as title,
        // Declaration order does not force a collection into the parent JOIN.
        #[from_query(query = valid)]
        seats: Vec<Seat> via show,
        #[from_query(query = listed)]
        lead: Option<Person>,
        id,
        #[from_query(many = Speaker, through(Appearance, show, speaker), query = guests, links = lineup)]
        panel: Vec<Person>,
    }
}

projection! {
    Slot for Appearance {
        slot,
        show: Meeting,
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
        #[from_query(query = listed)]
        lead: Option<Person>,
    }
}

const SHOWS: ManyToMany<Speaker, Appearance, Show> =
    ManyToMany::new(Appearance::SPEAKER, Appearance::SHOW);

projection! {
    Schedule for Speaker {
        name,
        #[from_query(links = lineup)]
        shows: Vec<Meeting> through SHOWS,
    }
}

projection! {
    Pass for Ticket { seat, show as event: Option<Meeting> }
}

#[derive(FromQuery)]
#[from_query(Appearance)]
struct Confirmed {
    #[from_query(column = slot)]
    _slot: Option<i64>,
    #[from_query(one, query = listed)]
    speaker: Person,
}

#[queryset(Show)]
impl ShowQueries {
    fn open_shows(self) -> Self {
        self.filter_expr(Show::OPEN.eq(true))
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
    .order_by(|s| (s.priority.asc(), s.id));
    cardinality::exercise().await?;
    let keys = [opening, other_team, preview, opening];
    let (batch, stats) = measure_queries(programs.get(keys)).await;
    let mut batch = batch?;
    assert_eq!(stats.statements, 3);
    assert_eq!(batch.len(), 4);
    assert!(batch[1].is_none());
    assert_eq!(batch[2].as_ref().unwrap().id, preview);
    assert!(batch[2].as_ref().unwrap().lead.is_none());
    let copy = batch.pop().unwrap().unwrap();
    let original = batch[0].as_mut().unwrap();
    assert_eq!(copy.id, opening);
    assert_eq!(original.id, opening);
    assert_eq!(original.lead, copy.lead);
    assert_eq!(original.panel, copy.panel);
    assert_eq!(original.seats, copy.seats);
    assert_eq!(original.seats[0].number, "3");
    original.seats.clear();
    assert_eq!(copy.seats.len(), 2);
    let joined = assert_queries(1, Meeting::get(keys)).await?;
    assert_eq!(joined[0].as_ref().unwrap().lead, copy.lead);
    assert!(joined[1].is_none());
    assert!(assert_queries(0, Program::get([])).await?.is_empty());
    let absent = assert_queries(1, programs.get([other_team])).await?;
    assert!(absent[0].is_none());
    let (count, stats) = measure_queries(programs.count()).await;
    assert_eq!(count?, 2);
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    assert!(assert_queries(1, programs.exists()).await?);
    let (ambiguous, stats) = measure_queries(programs.one()).await;
    assert!(matches!(ambiguous, Err(Error::MultipleObjects)));
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));

    // A normal first/page still loads both child sets for its chosen row.
    let first = assert_queries(3, programs.first()).await?.unwrap();
    assert_eq!(first.id, preview);
    assert_eq!(first.seats[0].number, "4");
    let page = programs.clone().clear_ordering().page((1, 1)).await?;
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
    let missing = programs.clone().filter_expr(Show::ID.eq(other_team));
    assert_eq!(assert_queries(1, missing.count()).await?, 0);
    assert!(!assert_queries(1, missing.exists()).await?);
    assert!(matches!(
        assert_queries(1, missing.one()).await,
        Err(Error::NotFound)
    ));
    let row = programs.filter(|s| s.id.eq(opening)).get(opening).await?;
    assert_eq!(row.id, opening);
    Ok(())
}

pub(super) async fn without_scope(tx: &mut Transaction, shows: &QuerySet<Show>) -> Result<()> {
    assert!(matches!(
        assert_queries(0, shows.page_as::<Program>(tx, 1, 3)).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

pub(super) async fn program(
    tx: &mut Transaction,
    shows: &QuerySet<Show>,
    ids: [Key<Show>; 4],
) -> Result<()> {
    nested(tx, ids).await?;
    // Meeting filters out the unlisted lead. Its filtered join cannot
    // supply the order for the original unfiltered relationship.
    let order = Show::order_by(|s| s.lead.name.asc());
    let by_name = assert_queries(1, order.page_as::<Meeting>(tx, 1, 4)).await?;
    assert_eq!(by_name.items[0].id, ids[1]);
    assert!(by_name.items[0].lead.is_none());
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
    assert_eq!(acts[0].show.id, ids[0]);
    assert_eq!(
        acts[0].show.lead.as_ref().unwrap().name.as_deref(),
        Some("Kim")
    );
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
    // An absent intermediate row cannot make a private grandchild readable.
    projection!(PrivateShow for Show { id as _id, lead as _lead: Option<Restricted> });
    projection!(PrivatePass for Ticket { seat as _seat, show as _show: Option<PrivateShow> });
    let unassigned = Ticket::filter(|t| t.show.is_null());
    assert!(matches!(
        assert_queries(0, unassigned.page_as::<PrivatePass>(tx, 1, 1)).await,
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

async fn nested(tx: &mut Transaction, ids: [Key<Show>; 4]) -> Result<()> {
    // Ticket -> Show -> Speaker. An absent parent, a filtered speaker and
    // a visible speaker with a null name are three distinct shapes.
    let tickets = Ticket::order_by_expr(Ticket::SEAT.asc());
    let (page, stats) = measure_queries(tickets.page_as::<Pass>(tx, 1, 6)).await;
    let rows = page?.items;
    assert_eq!((stats.statements, stats.rows_returned), (1, 6));
    assert_eq!(rows[0].seat, 1);
    assert_eq!(rows[0].event.as_ref().unwrap().id, ids[0]);
    assert_eq!(
        rows[0]
            .event
            .as_ref()
            .unwrap()
            .lead
            .as_ref()
            .unwrap()
            .name
            .as_deref(),
        Some("Kim")
    );
    assert!(rows[3].event.as_ref().unwrap().lead.is_none());
    assert!(rows[4].event.is_none());
    assert_eq!(
        rows[5].event.as_ref().unwrap().lead,
        Some(Person { name: None })
    );

    // A required edge cannot silently drop a parent or invent a default
    // result when the joined target is excluded by its own filter.
    let acts = Appearance::query();
    let first = assert_queries(1, acts.page_as::<Confirmed>(tx, 1, 2)).await?;
    assert!(first.has_next);
    assert_eq!(first.items[1].speaker.name.as_deref(), Some("Kim"));
    assert!(matches!(
        assert_queries(1, acts.page_as::<Confirmed>(tx, 2, 2)).await,
        Err(Error::NotFound)
    ));
    Ok(())
}
