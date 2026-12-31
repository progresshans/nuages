use nuages::{data::assert_queries, prelude::*};

#[derive(Model)]
#[model(name = "store.Offer", table = "store_offer")]
pub(super) struct Offer {
    id: UuidKey<Self>,
    code: String,
    stock: i64,
}

projection!(OfferCard for Offer { id, code });

async fn offer(code: &str) -> Result<Offer> {
    Offer::create([Offer::CODE.set(code.to_owned()), Offer::STOCK.set(3)]).await
}

#[atomic]
async fn add_and_fail() -> Result<()> {
    offer("cancelled").await?;
    Err(Error::Conflict("cancel"))
}

async fn interrupted() -> Result<()> {
    // The nested future holds a completed write but hasn't released its savepoint.
    let (ready, received) = tokio::sync::oneshot::channel();
    tokio::select! {
        outcome = atomic(async {
            offer("interrupted").await?;
            let _ = ready.send(());
            std::future::pending::<Result<()>>().await
        }) => outcome?,
        _ = received => {}
    }
    assert!(matches!(Offer::count().await, Err(Error::Storage)));
    Ok(())
}

// Numbered and cursor pages use the same frontend on a model, a query
// and a scalar view, retaining each query's own cursor identity.
async fn page_inputs() -> Result<()> {
    let key = CursorKey::new([17; 32]);
    let first = assert_queries(1, Offer::page((1, 2)))
        .await?
        .map(|row| row.id);
    let cards = assert_queries(1, OfferCard::page((1, 2)))
        .await?
        .map(|row| row.id);
    assert_eq!(first, cards);
    let limited = assert_queries(1, Offer::limit(2)).await?;
    assert_eq!(
        limited.iter().map(|o| o.id).collect::<Vec<_>>(),
        first.items
    );
    let card = assert_queries(1, OfferCard::offset(1).limit(1)).await?;
    assert_eq!(card[0].id, first.items[1]);
    assert_eq!(Offer::offset(1).limit(1).await?[0].id, card[0].id);
    assert_eq!(OfferCard::limit(1).await?[0].id, first.items[0]);
    assert!(matches!(Offer::one().await, Err(Error::MultipleObjects)));
    assert_eq!(&Offer::keys().await?[..2], first.items.as_slice());
    assert_eq!(Offer::aggregate(|o| o.id.count()).await?, 3);
    assert_eq!(Offer::aggregate_expr(Offer::ID.count()).await?, 3);
    assert!(first.has_next);
    let models = Offer::cursor_page(&key, (None, 2)).await?.map(|row| row.id);
    let views = OfferCard::cursor_page(&key, (None, 2))
        .await?
        .map(|row| row.id);
    assert_eq!(models.items, first.items);
    assert_eq!(views.items, first.items);

    let last = Offer::query().page((2, 2)).await?.map(|row| row.id);
    assert_eq!(last.items.len(), 1);
    assert!(!last.has_next);
    let rest = Offer::cursor_page(&key, (models.next.as_deref(), 2))
        .await?
        .map(|row| row.id);
    assert_eq!(rest.items, last.items);
    assert!(rest.next.is_none());
    let rest = OfferCard::cursor_page(&key, (views.next.as_deref(), 2))
        .await?
        .map(|row| row.id);
    assert_eq!(rest.items, last.items);
    assert!(rest.next.is_none());

    assert_queries(0, async {
        for page in [(0, 1), (1, 0), (u32::MAX, u32::MAX)] {
            assert!(matches!(
                Offer::page(page).await,
                Err(Error::Invalid("page"))
            ));
            assert!(matches!(
                OfferCard::page(page).await,
                Err(Error::Invalid("page"))
            ));
        }
        assert!(matches!(
            Offer::cursor_page(&key, (None, 0)).await,
            Err(Error::Invalid("page"))
        ));
        assert!(matches!(
            OfferCard::cursor_page(&key, (None, 0)).await,
            Err(Error::Invalid("page"))
        ));
    })
    .await;
    Ok(())
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let available = Offer::filter(|o| o.stock.gt(0)).order_by(|o| o.code);
    assert!(matches!(available.count().await, Err(Error::Schema(_))));
    let id = app
        .scope(async {
            assert!(!Offer::exists().await?);
            let first = offer("first").await?;
            let failed = add_and_fail().await;
            assert!(matches!(failed, Err(Error::Conflict("cancel"))));
            // Autocommit of the earlier write survived the failed block.
            assert_eq!(assert_queries(1, Offer::count()).await?, 1);
            assert_eq!(Offer::get(first.id).await?.stock, 3);
            assert_eq!(available.one().await?.id, first.id);
            let visible = available.clone().select::<OfferCard>();
            let planned: QuerySet<Offer> = available.clone();
            let rows = assert_queries(1, planned.limit(1)).await?;
            assert_eq!(rows[0].id, first.id);
            let cards = atomic(visible.clone().limit(1)).await?;
            assert_eq!(cards[0].code, "first");
            assert_eq!(
                assert_queries(1, visible.get(first.id)).await?.code,
                "first"
            );
            assert_eq!(visible.first().await?.unwrap().id, first.id);
            let absent = Offer::select::<OfferCard>().filter(|o| o.stock.gt(50));
            assert!(matches!(absent.get(first.id).await, Err(Error::NotFound)));
            atomic(async {
                offer("second").await?;
                assert!(matches!(
                    add_and_fail().await,
                    Err(Error::Conflict("cancel"))
                ));
                assert_eq!(available.count().await?, 2);
                assert!(matches!(visible.one().await, Err(Error::MultipleObjects)));
                let inner = atomic(offer("third")).await?;
                assert_eq!(available.clone().limit(1).all().await?[0].id, inner.id);
                assert_eq!(available.aggregate(|o| o.stock.sum()).await?, Some(9));
                assert!(matches!(
                    app.scope(Offer::get(first.id)).await,
                    Err(Error::Schema(_))
                ));
                assert!(
                    tokio::spawn(async { matches!(Offer::first().await, Err(Error::Schema(_))) })
                        .await
                        .unwrap()
                );
                Ok(())
            })
            .await?;
            page_inputs().await?;
            let page = visible.page((1, 2)).await?.map(|card| card.code);
            assert_eq!(page.next_number(), Some(2));
            assert_eq!(page.items, ["third", "second"]);
            let cards = assert_queries(1, visible.all()).await?;
            assert_eq!(
                cards.into_iter().map(|card| card.code).collect::<Vec<_>>(),
                ["third", "second", "first"]
            );
            let limited = visible.clone().offset(1).limit(1);
            let (middle, stats) = nuages::data::measure_queries(limited.all()).await;
            assert_eq!((stats.statements, stats.rows_returned), (1, 1));
            assert_eq!(middle?[0].code, "second");
            assert_eq!(limited.clone().offset(2).all().await?[0].id, first.id);
            assert!(limited.limit(0).all().await?.is_empty());
            assert_eq!(visible.clone().offset(2).all().await?.len(), 1);
            let key = CursorKey::new([5; 32]);
            let start = visible
                .cursor_page(&key, (None, 2))
                .await?
                .map(|card| card.code);
            assert_eq!(start.items, page.items);
            let last = visible
                .cursor_page(&key, (start.next.as_deref(), 2))
                .await?;
            assert_eq!(last.items[0].id, first.id);
            assert!(last.next.is_none());
            assert_eq!(available.keys().await?.len(), 3);
            let failed: Result<()> = atomic(async {
                atomic(offer("undo")).await?;
                assert!(matches!(app.transaction().await, Err(Error::Schema(_))));
                assert!(matches!(app.snapshot().await, Err(Error::Schema(_))));
                assert!(matches!(
                    app.auth()?.find_user("nobody").await,
                    Err(Error::Schema(_))
                ));
                // The rejected operation did not poison the one actual unit.
                assert_eq!(Offer::count().await?, 4);
                Err(Error::Conflict("outer"))
            })
            .await;
            assert!(matches!(failed, Err(Error::Conflict("outer"))));
            let abort = atomic(async {
                offer("discarded").await?;
                interrupted().await
            })
            .await;
            assert!(matches!(abort, Err(Error::Storage)));
            let abort = atomic(async {
                let (written, ready) = tokio::sync::oneshot::channel();
                let pending = Transaction::with(async |tx| {
                    tx.insert(vec![Offer::CODE.set("leased".into()), Offer::STOCK.set(5)])
                        .await?;
                    let _ = written.send(());
                    std::future::pending::<Result<()>>().await
                });
                tokio::select! {
                    outcome = pending => outcome?,
                    result = ready => result.unwrap(),
                }
                assert!(matches!(Offer::count().await, Err(Error::Storage)));
                Ok(())
            })
            .await;
            assert!(matches!(abort, Err(Error::Storage)));
            assert_eq!(Offer::count().await?, 3);
            let updated = available
                .update(first.id, None, [Offer::STOCK.set(0)])
                .await?;
            assert_eq!(updated.stock, 0);
            assert_eq!(available.all().await?.len(), 2);
            assert!(matches!(
                available.get(first.id).await,
                Err(Error::NotFound)
            ));
            let first_page = Offer::order_by(|o| o.code.asc())
                .cursor_page(&CursorKey::new([9; 32]), (None, 1))
                .await?;
            assert!(first_page.next.is_some());
            assert_eq!(first_page.items[0].id, first.id);
            Offer::delete(first.id, None).await?;
            assert_eq!(Offer::all().await?.len(), 2);
            Ok(first.id)
        })
        .await?;
    assert!(matches!(Offer::get(id).await, Err(Error::Schema(_))));
    let snapshot = app.snapshot().await?;
    assert!(matches!(
        snapshot.run(offer("readonly")).await,
        Err(Error::Forbidden)
    ));
    explicit_writes(app, id).await?;
    Ok(())
}

async fn explicit_writes(app: &Application, missing: UuidKey<Offer>) -> Result<()> {
    let in_stock = Offer::filter(|o| o.stock.gt(0));
    let plan = in_stock.clone().order_by(|o| o.code).for_update();
    // A lock needs an enclosing write unit. A conditional write can
    // commit as a single operation, without a preliminary SELECT.
    assert!(matches!(
        assert_queries(0, app.scope(plan.get(missing))).await,
        Err(Error::Schema(_))
    ));
    assert_eq!(
        assert_queries(1, app.scope(in_stock.update_where(|o| o.stock.set(4)))).await?,
        2
    );
    let changed = app.scope(Offer::values(|o| o.stock).all()).await?;
    assert_eq!(changed, [4, 4]);
    let keys = app.scope(Offer::keys()).await?;
    assert_eq!(
        app.scope(Offer::set_many(
            Offer::STOCK,
            keys.into_iter().map(|key| (key, 3)).collect()
        ))
        .await?,
        2
    );
    app.snapshot()
        .await?
        .run(async {
            assert!(matches!(plan.get([]).await, Err(Error::Forbidden)));
            assert!(matches!(
                in_stock.update_where(|o| o.stock.set(0)).await,
                Err(Error::Forbidden)
            ));
            Ok(())
        })
        .await?;

    let mut ids = app.scope(Offer::keys()).await?;
    ids.sort_unstable();
    ids.reverse();
    assert_eq!(ids.len(), 2);
    app.transaction()
        .await?
        .run(async {
            let rows: Vec<Offer> = assert_queries(1, plan.get(&ids)).await?;
            assert_eq!(rows.iter().map(|v| v.id).collect::<Vec<_>>(), ids);
            let first: Offer = assert_queries(1, Offer::for_update().get(ids[0])).await?;
            assert_eq!(first.id, ids[0]);
            assert!(assert_queries(0, plan.get([])).await?.is_empty());
            assert!(matches!(
                assert_queries(0, plan.get([ids[0], ids[0]])).await,
                Err(Error::Invalid("duplicate lock key"))
            ));
            assert!(matches!(
                plan.get([missing, ids[0]]).await,
                Err(Error::NotFound)
            ));
            assert!(matches!(
                Offer::filter(|o| o.stock.lt(0))
                    .for_update()
                    .get(ids[0])
                    .await,
                Err(Error::NotFound)
            ));
            let undo: Result<()> = atomic(async {
                let count = in_stock
                    .update_where(|o| o.stock.set_expr(o.stock.expr() - 1))
                    .await?;
                assert_eq!(count, 2);
                assert_eq!(Offer::get(ids[0]).await?.stock, 2);
                Err(Error::Conflict("rollback"))
            })
            .await;
            assert!(matches!(undo, Err(Error::Conflict("rollback"))));
            assert_eq!(Offer::get(ids[0]).await?.stock, 3);
            Ok(())
        })
        .await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn interleaved_applications_do_not_change_a_query() -> Result<()> {
    let left = App::new("Left").model::<Offer>().test().await?;
    let right = App::new("Right").model::<Offer>().test().await?;
    let query = Offer::filter(|o| o.stock.gt(0));
    let (one, none) = tokio::join!(
        left.scope(async {
            offer("local").await?;
            query.count().await
        }),
        right.scope(async {
            tokio::task::yield_now().await;
            query.count().await
        })
    );
    assert_eq!((one?, none?), (1, 0));
    assert_eq!(right.scope(query.count()).await?, 0);
    Ok(())
}
