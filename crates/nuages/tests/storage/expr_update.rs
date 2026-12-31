use nuages::prelude::*;

mod batch;
mod custom;
mod deferred;
mod json_edit;
mod number;
mod scalar;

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
    let app = custom::register(app);
    let app = json_edit::register(batch::register(app));
    scalar::register(app.model::<Event>().model::<Price>().model::<Folder>())
}

async fn reserve(app: &Application, id: UuidKey<Event>) -> Result<u64> {
    let bookable = Event::filter(|e| e.id.eq(id) & e.remaining.gt(0));
    app.transaction()
        .await?
        .run(bookable.update_where(|e| {
            [
                e.remaining.set_expr(e.remaining.expr() - 1),
                e.used.set_expr(e.used.expr() + 1),
            ]
        }))
        .await
}

pub(super) async fn exercise(app: &Application, engine: &str) -> Result<()> {
    custom::exercise(app).await?;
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
    let prices = QuerySet::<Price>::new(Filter::all());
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
    assert!(matches!(
        app.scope(atomic(prices.update_where_expr(adjust()))).await,
        Err(Error::Invalid(_))
    ));

    // Each contender opens a separate transaction. No read of the seat count
    // is required before either write.
    let (a, b) = tokio::join!(reserve(app, event.id), reserve(app, event.id));
    let mut results = [a?, b?];
    results.sort();
    assert_eq!(results, [0, 1]);
    let mut tx = app.transaction().await?;
    let query = QuerySet::new(Event::ID.eq(event.id));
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
    number::exercise(app, price.id).await?;
    scalar::exercise(app, event.id, engine).await?;
    json_edit::exercise(app, event.id, engine).await?;
    related_writes(app).await?;
    batch::exercise(app).await?;
    deferred::check(app).await
}

#[derive(Model)]
#[model(name = "capacity.Folder", table = "capacity_folder")]
struct Folder {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    parent: Option<Ref<Self>>,
    active: bool,
    priority: i64,
}

async fn related_writes(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let all = QuerySet::<Folder>::new(Filter::all());
    let folder = || vec![Folder::ACTIVE.set(true), Folder::PRIORITY.set(0)];
    // Insert the middle node before its parent. Changing the middle
    // node's active flag must not hide its parent in the same UPDATE.
    let mid = tx.insert(folder()).await?.id;
    let root = tx.insert(folder()).await?.id;
    let leaf = tx.insert(folder()).await?.id;
    let other = tx.insert(folder()).await?.id;
    for (id, parent) in [(mid, root), (leaf, mid)] {
        tx.update(
            &all,
            id,
            None,
            vec![Folder::PARENT.set(Some(Ref::new(parent)))],
        )
        .await?;
    }
    let child = Filter::related(Folder::PARENT, Folder::ACTIVE.eq(true));
    let grandparent = QuerySet::new(Filter::related(Folder::PARENT, child.clone()));
    assert_eq!(
        tx.update(&grandparent, root, None, vec![Folder::PRIORITY.set(1)])
            .await?
            .priority,
        1
    );
    let parents = QuerySet::new(child.or(Folder::PRIORITY.eq(-1)));
    assert_eq!(
        tx.set_many(&parents, Folder::PRIORITY, vec![(root, 2), (mid, 3)])
            .await?,
        2
    );
    assert_eq!(
        tx.update_where(&parents, vec![Folder::ACTIVE.set(false)])
            .await?,
        2
    );
    for id in [root, mid] {
        assert!(!tx.get(&all, id).await?.active);
    }
    assert!(tx.get(&all, leaf).await?.active);
    assert!(tx.get(&all, other).await?.active);
    // The unrelated root's NULL parent must not poison a negated lookup.
    let leaves = QuerySet::new(!Filter::related(Folder::PARENT, Filter::all()));
    assert!(matches!(
        tx.delete(&leaves, mid, None).await,
        Err(Error::NotFound)
    ));
    tx.delete(&leaves, leaf, None).await?;
    tx.rollback().await
}
