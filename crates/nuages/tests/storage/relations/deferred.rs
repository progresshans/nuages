use super::*;
use nuages::data::{Deferred, FetchMode::*, assert_queries, measure_queries};

fn by_seat() -> QuerySet<Ticket> {
    Ticket::order_by(|t| t.seat.asc())
}

pub(super) async fn exercise() -> Result<Deferred<Ticket>> {
    let first = by_seat().first().await?.unwrap();
    let name = assert_queries(1, first.load(|t| t.team.name)).await?;
    assert_eq!(name, "A");
    let opening = first.load(|t| t.show.team.name).await?;
    assert_eq!(opening.as_deref(), Some("A"));
    assert!(matches!(
        assert_queries(0, first.load(|t| t.show.lead.notes)).await,
        Err(Error::Forbidden)
    ));

    let strict = by_seat().fetch_mode(Strict).get(first.id).await?;
    assert_eq!(strict.show.unwrap().id(), first.show.unwrap().id());
    assert!(matches!(
        assert_queries(0, strict.load(|t| t.show.name)).await,
        Err(Error::Invalid(_))
    ));

    let single = assert_queries(1, by_seat().fetch_mode(Single).limit(3)).await?;
    assert_queries(3, async {
        for row in &single {
            let name = row.load(|t| t.show.name).await?;
            assert_eq!(name.as_deref(), Some("Opening"));
            assert_eq!(row.load(|t| t.show.name).await?, name);
        }
        Ok::<_, Error>(())
    })
    .await?;

    let page = assert_queries(1, by_seat().fetch_mode(Peers).page((1, 4))).await?;
    assert!(page.has_next);
    let mut rows = page.items;
    let (both, stats) = measure_queries(async {
        tokio::join!(rows[0].load(|t| t.show.name), rows[3].load(|t| t.show.name))
    })
    .await;
    assert_eq!(both.0?.as_deref(), Some("Opening"));
    assert_eq!(both.1?.as_deref(), Some("Preview"));
    assert_eq!((stats.statements, stats.rows_returned), (1, 4));
    assert_eq!(
        assert_queries(0, rows[1].load(|t| t.show.name)).await?,
        Some("Opening".into())
    );
    assert_eq!(
        assert_queries(1, rows[2].load(|t| t.show.team.name))
            .await?
            .as_deref(),
        Some("A")
    );
    for _ in 0..2 {
        assert!(matches!(
            assert_queries(0, rows[0].load(|t| t.show.lead.notes)).await,
            Err(Error::Forbidden)
        ));
    }
    let others = by_seat().fetch_mode(Peers).offset(4).limit(2).await?;
    assert_eq!(
        assert_queries(1, others[0].load(|t| t.show.name)).await?,
        None
    );
    assert_eq!(
        assert_queries(0, others[1].load(|t| t.show.name))
            .await?
            .as_deref(),
        Some("Closing")
    );
    // Drop the future before polling. A later read must remain usable.
    drop(rows[0].load(|t| t.show.priority));
    assert_eq!(
        assert_queries(1, rows[0].load(|t| t.show.priority)).await?,
        Some(1)
    );
    Ok(rows.remove(0))
}

pub(super) async fn invalidation(
    app: &Application,
    schedule: &Schedule,
    escaped: Deferred<Ticket>,
) -> Result<()> {
    let mut tx = app.transaction().await?;
    tx.scope(schedule.team)?;
    // A transaction selected explicitly is not the application that
    // happens to be current. Never let that other binding supply a load.
    app.scope(async {
        let result = assert_queries(0, by_seat().page_as::<Deferred<Ticket>>(&mut tx, 1, 2)).await;
        assert!(matches!(result, Err(Error::Invalid(_))));
        Ok(())
    })
    .await?;
    tx.run(async {
        // Even the same actor and organization in a later transaction must
        // not be able to reuse the completed query's in-memory result.
        assert!(matches!(
            assert_queries(0, escaped.load(|t| t.show.name)).await,
            Err(Error::Invalid(_))
        ));
        let tickets = by_seat().fetch_mode(Peers).limit(2).await?;
        assert_eq!(
            tickets[0].load(|t| t.show.name).await?.as_deref(),
            Some("Opening")
        );
        let result: Result<()> = atomic(async {
            assert!(matches!(
                tickets[1].load(|t| t.show.name).await,
                Err(Error::Invalid(_))
            ));
            Show::update(schedule.ids[0], None, [Show::NAME.set("Preview X".into())]).await?;
            Err(Error::Invalid("abort preview"))
        })
        .await;
        assert!(matches!(result, Err(Error::Invalid("abort preview"))));
        assert_eq!(
            assert_queries(1, tickets[1].load(|t| t.show.name))
                .await?
                .as_deref(),
            Some("Opening")
        );
        Show::update(schedule.ids[0], None, [Show::NAME.set("Updated".into())]).await?;
        assert_eq!(
            assert_queries(1, tickets[0].load(|t| t.show.name))
                .await?
                .as_deref(),
            Some("Updated")
        );
        Show::update(schedule.ids[0], None, [Show::NAME.set("Opening".into())]).await?;
        Ok(())
    })
    .await
}

pub(super) async fn batches() -> Result<()> {
    let series = Ticket::filter(|t| t.show.name.eq("Series")).fetch_mode(Peers);
    let rows = assert_queries(1, series.all()).await?;
    assert_eq!(rows.len(), 905);
    let (name, stats) = measure_queries(rows[0].load(|t| t.show.name)).await;
    assert_eq!(name?.as_deref(), Some("Series"));
    assert_eq!((stats.statements, stats.rows_returned), (2, 905));
    assert_eq!(
        assert_queries(0, rows[904].load(|t| t.show.name))
            .await?
            .as_deref(),
        Some("Series")
    );
    Ok(())
}
