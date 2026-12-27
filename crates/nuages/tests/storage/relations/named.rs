//! Named rows reuse the scopes, joins, batches and target order of the
//! explicit eager plans on the same fixture.
use super::*;
use nuages::data::{assert_queries, measure_queries};

#[derive(Debug, PartialEq, FromQuery)]
#[from_query(Speaker)]
struct Person {
    name: Option<String>,
}

#[derive(Debug, PartialEq, FromQuery)]
#[from_query(Ticket)]
struct Seat {
    #[from_query(column = seat, display)]
    number: String,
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

#[derive(FromQuery)]
#[from_query(Show)]
struct Program {
    #[from_query(column = name)]
    title: String,
    // Declaration order does not force a collection into the parent JOIN.
    #[from_query(many = Ticket, via = show, query = valid)]
    seats: Vec<Seat>,
    #[from_query(one = Speaker, query = listed)]
    lead: Option<Person>,
    id: Key<Show>,
    #[from_query(many = Speaker, through(Appearance, show, speaker), query = guests, links = lineup)]
    panel: Vec<Person>,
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
