use super::*;
use std::cell::Cell;

projection!(Byline for Speaker { name });
projection!(ShowCard for Show { name as title, lead: Option<Byline> });

fn private_probe() -> QuerySet<Speaker> {
    Speaker::filter(|s| s.notes.is_null())
}
projection!(Probe for Show {
    name as _title,
    #[from_query(query = private_probe)]
    lead as _lead: Option<Byline>,
});

// A second evaluation would change the checked predicate. Keep the
// counter local to each invocation of the storage fixture.
tokio::task_local! {
    static CALLS: Cell<usize>;
}
fn alternating_lead() -> QuerySet<Speaker> {
    let n = CALLS.with(Cell::get);
    CALLS.with(|calls| calls.set(n + 1));
    if n.is_multiple_of(2) {
        Speaker::filter(|s| s.listed)
    } else {
        private_probe()
    }
}
projection!(ConditionalCard for Show {
    id,
    #[from_query(query = alternating_lead)]
    lead: Option<Byline>,
});

async fn checked_once(schedule: &Schedule) -> Result<()> {
    let tickets = Ticket::filter(|t| t.seat.eq(1));
    let cards = tickets
        .clone()
        .prefetch(|t| t.show.query(ConditionalCard::query()));
    let inline = tickets.with(|t| t.show.query(ConditionalCard::query()));
    let teams = Team::prefetch(|t| t.shows.query(ConditionalCard::query()));
    assert_eq!(CALLS.with(Cell::get), 0);

    let page = assert_queries(2, cards.page((1, 1))).await?;
    let show = page.items[0].show.as_ref().unwrap();
    assert_eq!(show.lead.as_ref().unwrap().name.as_deref(), Some("Kim"));
    assert_eq!(CALLS.with(Cell::get), 1);
    // A second execution must check the new, forbidden predicate before SQL.
    assert!(matches!(
        assert_queries(0, cards.count()).await,
        Err(Error::Forbidden)
    ));
    let ticket = assert_queries(1, inline.first()).await?.unwrap();
    assert_eq!(ticket.show.as_ref().unwrap().id, schedule.ids[0]);
    assert_eq!(CALLS.with(Cell::get), 3);
    assert!(matches!(
        assert_queries(0, inline.limit(0).all()).await,
        Err(Error::Forbidden)
    ));
    let team = assert_queries(2, teams.get(schedule.team)).await?;
    let preview = team.shows.iter().find(|s| s.id == schedule.ids[1]).unwrap();
    assert!(preview.lead.is_none());
    assert_eq!(CALLS.with(Cell::get), 5);
    assert!(matches!(
        assert_queries(0, teams.exists()).await,
        Err(Error::Forbidden)
    ));
    assert_eq!(CALLS.with(Cell::get), 6);
    assert_eq!(assert_queries(1, cards.count()).await?, 1);
    assert_eq!(CALLS.with(Cell::get), 7);
    Ok(())
}

#[derive(FromQuery)]
#[from_query(Speaker)]
struct Private {
    #[from_query(column = notes)]
    _note: Option<String>,
}

pub(super) async fn exercise(schedule: &Schedule) -> Result<()> {
    CALLS.scope(Cell::new(0), checked_once(schedule)).await?;
    // The complete speaker has private notes. This view is explicitly
    // limited to the name, including an actual nullable name.
    let guests = || {
        Byline::filter(|s| s.listed)
            .order_by(|s| s.name.asc())
            .limit(1)
    };
    let program = Show::with(|s| s.lead.query(Speaker::select::<Byline>()))
        .prefetch(|s| s.speakers.query(guests()))
        .with(|s| s.speakers.query(guests()));
    assert_eq!(assert_queries(1, program.count()).await?, 4);
    let (rows, stats) = measure_queries(program.all()).await;
    let rows = rows?;
    assert_eq!((stats.statements, stats.rows_returned), (2, 7));
    assert_eq!(rows[0].lead.as_ref().unwrap().name.as_deref(), Some("Kim"));
    assert_eq!(rows[0].speakers.len(), 1);
    assert_eq!(rows[0].speakers[0].name.as_deref(), Some("Kim"));
    assert!(rows[2].lead.is_none() && rows[2].speakers.is_empty());
    assert!(rows[3].lead.as_ref().unwrap().name.is_none());

    // The child's key is used internally to attach one shared view, even
    // though neither the key nor the full show is part of that result.
    let cards = Ticket::with(|t| t.show)
        .prefetch(|t| t.show.query(ShowCard::query()))
        .order_by(|t| t.seat.asc())
        .limit(3);
    let (tickets, stats) = measure_queries(cards.all()).await;
    let tickets = tickets?;
    assert_eq!((stats.statements, stats.rows_returned), (2, 4));
    assert_eq!(tickets[0].model().show.unwrap().id(), schedule.ids[0]);
    let show = tickets[0].show.as_ref().unwrap();
    assert_eq!(show.title, "Opening");
    assert_eq!(show.lead.as_ref().unwrap().name.as_deref(), Some("Kim"));
    assert!(std::sync::Arc::ptr_eq(
        show,
        tickets[2].show.as_ref().unwrap()
    ));

    // An implicit path can be refined to a named result. Two explicit
    // child queries requesting different output types must not overwrite
    // one another, even when both come from the same predicate tree.
    let source = Show::query();
    let full = Ticket::with(|t| t.show.query(source.clone()));
    let conflict = full.prefetch(|t| t.show.query(source.select::<ShowCard>()));
    assert!(matches!(
        assert_queries(0, conflict.first()).await,
        Err(Error::Invalid("conflicting relation queries"))
    ));

    let nested = Ticket::prefetch(|t| t.show.query(Probe::query()));
    assert!(matches!(
        assert_queries(0, nested.exists()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, nested.limit(0).all()).await,
        Err(Error::Forbidden)
    ));
    let private = Show::with(|s| s.lead.query(Speaker::select::<Private>()));
    assert!(matches!(
        assert_queries(0, private.first()).await,
        Err(Error::Forbidden)
    ));
    let probe = Byline::filter(|p| p.notes.is_null());
    let denied = Show::prefetch(|s| s.speakers.query(probe.limit(0)));
    assert!(matches!(
        assert_queries(0, denied.first()).await,
        Err(Error::Forbidden)
    ));
    let hidden_sort = Byline::query().order_by(|p| p.notes.asc());
    let denied = Show::with(|s| s.lead.query(hidden_sort));
    assert!(matches!(
        assert_queries(0, denied.limit(0).all()).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}
