//! The same plan before and after the resource is mounted. DISTINCT is
//! based on the requested scalar or tuple, even when all values are NULL.
use super::*;

pub(super) async fn storage(ids: &[Key<Item>]) -> Result<()> {
    let base = Item::filter(|i| i.live).stocked().order_by(|i| i.units);
    let mixed = base
        .clone()
        .values(|i| (i.category, i.units, i.note.length()));
    let (one, stats) = measure_queries(mixed.first()).await;
    assert_eq!(one?, Some(("B".into(), 7, 6)));
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    let (ambiguous, stats) = measure_queries(mixed.one()).await;
    assert!(matches!(ambiguous, Err(Error::MultipleObjects)));
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));
    assert_eq!(
        assert_queries(1, mixed.get(ids[4])).await?,
        ("B".into(), 7, 6)
    );
    assert!(matches!(mixed.get(ids[2]).await, Err(Error::NotFound)));
    let request = [ids[0], ids[2], ids[4], ids[0], Key::new(9900)?];
    let (batch, stats) = measure_queries(mixed.get(request)).await;
    assert_eq!(
        batch?,
        [
            Some(("A".into(), 2, 6)),
            None,
            Some(("B".into(), 7, 6)),
            Some(("A".into(), 2, 6)),
            None,
        ]
    );
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));
    assert!(assert_queries(0, mixed.get([])).await?.is_empty());
    let first = assert_queries(1, mixed.page((1, 2))).await?;
    assert_eq!(
        first.items,
        [("B".to_owned(), 7, 6), ("B".to_owned(), 4, 6)]
    );
    assert!(first.has_next);
    let key = CursorKey::generate()?;
    let cursor = assert_queries(1, mixed.cursor_page(&key, (None, 2))).await?;
    assert_eq!(cursor.items, first.items);
    assert!(cursor.next.is_some());
    let rest = mixed.cursor_page(&key, (cursor.next.as_deref(), 2)).await?;
    assert_eq!(rest.items, mixed.page((2, 2)).await?.items);
    assert!(rest.next.is_none());
    assert_eq!(mixed.count().await?, 4);
    let range = mixed.clone().offset(1).limit(3).offset(2).limit(2);
    let (slice, stats) = measure_queries(range.all()).await;
    assert_eq!(slice?, [("A".to_owned(), 3, 6), ("A".to_owned(), 2, 6)]);
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));
    assert_eq!(range.await?, mixed.page((2, 2)).await?.items);
    assert!(mixed.limit(0).await?.is_empty());
    assert_eq!(base.clone().values(|i| i.units).offset(2).await?, [3, 2]);

    let categories = Item::values_expr(Item::CATEGORY).distinct();
    assert_eq!(categories.all().await?, ["A", "B"]);
    assert_eq!(
        assert_queries(1, categories.get(&ids[..2])).await?,
        [Some("A".into()), Some("A".into())]
    );
    assert!(matches!(
        assert_queries(0, categories.cursor_page(&key, (None, 1))).await,
        Err(Error::Invalid(_))
    ));
    let (count, stats) = measure_queries(categories.count()).await;
    assert_eq!(count?, 2);
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    assert_eq!(categories.clone().offset(1).limit(1).await?, ["B"]);
    assert!(categories.exists().await?);
    assert!(!categories.filter(|i| i.units.gt(10)).exists().await?);
    let nulls = Item::values(|i| i.reserve).distinct();
    assert_eq!(
        nulls.get([ids[0], Key::new(9900)?]).await?,
        [Some(None), None]
    );
    assert_eq!(nulls.count().await?, 1);
    assert_eq!(nulls.all().await?, [None]);
    assert_eq!(nulls.first().await?, Some(None));
    assert_eq!(nulls.one().await?, None);
    let empty = nulls.filter(|i| i.units.gt(10));
    assert_eq!(empty.first().await?, None);
    assert!(matches!(empty.one().await, Err(Error::NotFound)));
    let pairs = Item::values(|i| (i.category, i.reserve)).distinct();
    assert_eq!(pairs.count().await?, 2);
    assert_eq!(pairs.all().await?, [("A".into(), None), ("B".into(), None)]);

    let invalid = base.values(|i| i.category).distinct();
    assert!(matches!(
        assert_queries(0, invalid.get([])).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        assert_queries(0, invalid.count()).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        assert_queries(0, invalid.exists()).await,
        Err(Error::Invalid(_))
    ));
    let hidden = Item::values(|i| i.live);
    assert!(matches!(
        assert_queries(0, hidden.get([])).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, hidden.count()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, hidden.exists()).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

pub(super) async fn visible(mut source: impl ReadScope<Item>) -> Result<()> {
    let key = CursorKey::generate()?;
    {
        let mut named = source.branch().stocked().select::<Entry>();
        assert_eq!(assert_queries(1, named.count()).await?, 4);
        assert!(assert_queries(1, named.exists()).await?);
    }
    let mut categories = source.branch().values(|i| i.category).distinct();
    let page = assert_queries(1, categories.page(1)).await?;
    assert_eq!(page.items, ["A"]);
    assert!(page.has_next);
    // A branch keeps DISTINCT while its additional condition remains local.
    let mut only_b = categories.branch().filter(|i| i.category.eq("B"));
    assert_eq!(assert_queries(1, only_b.count()).await?, 1);
    drop(only_b);
    assert_eq!(categories.count().await?, 2);
    assert!(matches!(
        assert_queries(0, categories.cursor_page(&key, None)).await,
        Err(Error::Invalid(_))
    ));
    assert!(categories.exists().await?);
    assert_eq!(categories.offset(1).limit(1).await?, ["B"]);
    let id = source
        .branch()
        .filter(|i| i.units.eq(7))
        .values(|i| i.id)
        .one()
        .await?;
    let mut nulls = source.branch().values_expr(Item::RESERVE).distinct();
    assert!(assert_queries(0, nulls.get([])).await?.is_empty());
    assert_eq!(
        assert_queries(1, nulls.get([id, Key::new(i64::MAX)?, id])).await?,
        [Some(None), None, Some(None)]
    );
    let page = assert_queries(1, nulls.branch().page(1)).await?;
    assert_eq!(page.items, [None]);
    assert!(!page.has_next);
    assert_eq!(nulls.first().await?, Some(None));
    assert_eq!(nulls.one().await?, None);
    drop(nulls);
    let visible = source.branch().stocked().order_by(|i| i.units);
    let mut values = visible.values(|i| (i.category, i.units));
    assert_eq!(values.first().await?, Some(("B".into(), 7)));
    assert_eq!(values.get(id).await?, ("B".into(), 7));
    let (batch, stats) = measure_queries(values.get([id, id])).await;
    assert_eq!(batch?, [Some(("B".into(), 7)), Some(("B".into(), 7))]);
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    assert!(matches!(
        values.get(Key::new(i64::MAX)?).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(values.one().await, Err(Error::MultipleObjects)));
    assert_eq!(values.count().await?, 4);
    assert_eq!(values.page((1, 1)).await?.items, [("B".into(), 7)]);
    let first = values.cursor_page(&key, None).await?;
    assert_eq!(first.items, [("B".into(), 7)]);
    let next = values.cursor_page(&key, first.next.as_deref()).await?;
    assert_eq!(next.items, [("B".into(), 4)]);
    let mut part = values.offset(1).limit(1);
    assert_eq!(part.all().await?, [("B".into(), 4)]);
    assert_eq!(part.await?, [("B".into(), 4)]);
    assert!(
        source
            .branch()
            .values(|i| i.units)
            .limit(0)
            .await?
            .is_empty()
    );
    assert!(matches!(
        source.branch().values(|i| i.units).limit(2).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        source.values(|i| i.units).offset(1).await,
        Err(Error::Invalid(_))
    ));
    Ok(())
}

pub(super) async fn restricted(app: &Application, tx: &mut Transaction) -> Result<()> {
    let (result, stats) = measure_queries(async {
        assert!(matches!(
            app.scope(Item::values(|i| i.category).count()).await,
            Err(Error::Forbidden)
        ));
        let mut hidden = STOCK.read(tx)?.values(|i| i.price);
        assert!(matches!(hidden.get([]).await, Err(Error::Forbidden)));
        assert!(matches!(hidden.first().await, Err(Error::Forbidden)));
        assert!(matches!(hidden.one().await, Err(Error::Forbidden)));
        assert!(matches!(
            hidden.get(Key::new(1)?).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(hidden.count().await, Err(Error::Forbidden)));
        assert!(matches!(
            hidden.cursor_page(&CursorKey::generate()?, None).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(hidden.exists().await, Err(Error::Forbidden)));
        assert!(matches!(hidden.limit(0).await, Err(Error::Forbidden)));
        let mut denied = STOCK.read(tx)?.values(|i| i.note).distinct();
        assert!(matches!(
            denied.get([Key::new(1)?]).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            denied.get(Key::new(1)?).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(denied.count().await, Err(Error::Forbidden)));
        assert!(matches!(denied.page(1).await, Err(Error::Forbidden)));
        let mut invalid = STOCK
            .read(tx)?
            .order_by(|i| i.units.asc())
            .values(|i| i.category)
            .distinct();
        assert!(matches!(invalid.exists().await, Err(Error::Invalid(_))));
        assert!(matches!(invalid.get([]).await, Err(Error::Invalid(_))));
        assert!(matches!(invalid.page(1).await, Err(Error::Invalid(_))));
        let mut narrow = tx.resource::<Item>("stock.labels")?.values(|i| i.units);
        assert!(matches!(narrow.page(1).await, Err(Error::Forbidden)));
        Ok::<_, Error>(())
    })
    .await;
    result?;
    assert_eq!(stats.statements, 0);
    Ok(())
}
