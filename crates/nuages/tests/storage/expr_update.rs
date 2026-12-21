use nuages::prelude::*;

#[derive(Model)]
#[model(name = "capacity.Event", table = "capacity_event")]
struct Event {
    id: UuidKey<Self>,
    #[column(min = 0)]
    remaining: i64,
    used: i64,
    limit_per_person: i64,
    label: String,
}

#[derive(Model)]
#[model(name = "capacity.Price", table = "capacity_price")]
struct Price {
    id: Key<Self>,
    usd: Decimal<12, 2>,
    version: Revision,
}
pub(super) fn register(app: App) -> App {
    app.model::<Event>().model::<Price>()
}

async fn reserve(app: &Application, id: UuidKey<Event>) -> Result<u64> {
    let mut tx = app.transaction().await?;
    let bookable = Query::new(Event::ID.eq(id)).filter(Event::REMAINING.gt(0));
    let count = tx
        .update_where(
            &bookable,
            vec![
                Event::REMAINING.set_expr(Event::REMAINING.expr() - 1),
                Event::USED.set_expr(Event::USED.expr() + 1),
            ],
        )
        .await?;
    tx.commit().await?;
    Ok(count)
}

pub(super) async fn exercise(app: &Application, _: &std::path::Path) -> Result<()> {
    let mut tx = app.transaction().await?;
    let event = tx
        .insert(vec![
            Event::REMAINING.set(1),
            Event::USED.set(4),
            Event::LIMIT_PER_PERSON.set(3),
            Event::LABEL.set("open".into()),
        ])
        .await?;
    let price = tx.insert(vec![Price::USD.set("19.20".parse()?)]).await?;
    let prices = Query::<Price>::new(Filter::all());
    assert!(matches!(
        tx.update_where(&prices, vec![Price::USD.set("5".parse()?)])
            .await,
        Err(Error::Invalid(_))
    ));
    let discount: Decimal<12, 2> = "0.15".parse()?;
    let adjust = || vec![Price::USD.set_expr(Price::USD.expr() - discount)];
    assert!(tx.insert(adjust()).await.is_err());
    let next = tx
        .update(&prices, price.id, Some(price.version), adjust())
        .await?;
    assert_eq!(next.usd.to_string(), "19.05");
    assert_eq!(next.version.get(), 2);
    assert!(matches!(
        tx.update(&prices, price.id, Some(price.version), adjust())
            .await,
        Err(Error::StaleVersion)
    ));
    tx.commit().await?;

    // Each contender opens a separate transaction. No read of the seat count
    // is required before either write.
    let (a, b) = tokio::join!(reserve(app, event.id), reserve(app, event.id));
    let mut results = [a?, b?];
    results.sort();
    assert_eq!(results, [0, 1]);
    let mut tx = app.transaction().await?;
    let query = Query::new(Event::ID.eq(event.id));
    let final_row = tx.one(&query).await?;
    assert_eq!((final_row.remaining, final_row.used), (0, 5));
    assert!(
        tx.update_where(
            &query,
            vec![
                Event::LIMIT_PER_PERSON.set(1),
                Event::USED.set_expr(Event::LIMIT_PER_PERSON.expr() * 2)
            ]
        )
        .await
        .is_err()
    );
    let label = ValueExpr::when(
        Event::REMAINING.eq(0),
        ValueExpr::literal("sold out".to_string()),
        Event::LABEL.expr(),
    );
    let updated = tx
        .update(
            &query,
            event.id,
            None,
            vec![
                Event::LABEL.set_expr(label),
                Event::USED.set_expr(Event::LIMIT_PER_PERSON.expr() * 2 + Event::USED.expr()),
            ],
        )
        .await?;
    assert_eq!(updated.label, "sold out");
    assert_eq!(updated.used, 11);
    tx.commit().await?;

    // An overflowing subtraction must not silently round back to i64::MIN.
    let mut tx = app.transaction().await?;
    tx.update_where(&query, vec![Event::USED.set(i64::MIN)])
        .await?;
    let overflow = tx
        .update_where(&query, vec![Event::USED.set_expr(Event::USED.expr() - 1)])
        .await;
    assert!(matches!(overflow, Err(Error::Constraint)), "{overflow:?}");
    tx.rollback().await?;
    Ok(())
}
