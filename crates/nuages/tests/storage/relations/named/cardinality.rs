use super::*;

#[derive(FromQuery)]
#[from_query(Speaker)]
struct HiddenName {
    #[from_query(column = notes)]
    _notes: Option<String>,
}

#[derive(FromQuery)]
#[from_query(Show)]
struct HiddenLead {
    #[from_query(column = id)]
    _id: Key<Show>,
    #[from_query(one = Speaker, column = lead)]
    _lead: Option<HiddenName>,
}

// Both factories reach an audited model through an otherwise valid query.
// The forbidden target is not part of the returned scalar selection.
fn restricted_tickets() -> QuerySet<Ticket> {
    Ticket::filter(|t| t.show.lead.reviews.exists())
}

fn restricted_links() -> QuerySet<Appearance> {
    Appearance::filter(|a| a.speaker.reviews.exists())
}

#[derive(FromQuery)]
#[from_query(Show)]
struct RestrictedTickets {
    #[from_query(column = id)]
    _id: Key<Show>,
    #[from_query(many = Ticket, via = show, query = restricted_tickets)]
    _tickets: Vec<Seat>,
}

#[derive(FromQuery)]
#[from_query(Show)]
struct RestrictedGuests {
    #[from_query(column = id)]
    _id: Key<Show>,
    #[from_query(many = Speaker, through(Appearance, show, speaker), links = restricted_links)]
    _guests: Vec<Person>,
}

pub(super) async fn exercise() -> Result<()> {
    // No materialized rows or batch queries, even with multiple collections.
    assert_eq!(assert_queries(1, Schedule::count()).await?, 3);
    assert!(assert_queries(1, Schedule::exists()).await?);
    assert!(assert_queries(1, Lineup::exists()).await?);
    let (_, stats) = measure_queries(async {
        assert!(matches!(HiddenName::count().await, Err(Error::Forbidden)));
        assert!(matches!(HiddenLead::exists().await, Err(Error::Forbidden)));
        assert!(matches!(HiddenLead::get([]).await, Err(Error::Forbidden)));
        assert!(matches!(
            RestrictedTickets::get([]).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            RestrictedGuests::get([]).await,
            Err(Error::Forbidden)
        ));
        let none = RestrictedTickets::filter_expr(Filter::none());
        assert!(matches!(none.count().await, Err(Error::Forbidden)));
        assert!(matches!(none.exists().await, Err(Error::Forbidden)));
        assert!(matches!(
            RestrictedGuests::count().await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            RestrictedGuests::exists().await,
            Err(Error::Forbidden)
        ));
    })
    .await;
    assert_eq!(stats.statements, 0);
    Ok(())
}
