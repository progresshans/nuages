//! Stock adjustments from a reconciliation job. Every supplied key must
//! still be visible, and a stale count invalidates the whole batch.
use super::{Event, Folder};
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "warehouse.Count", table = "warehouse_count")]
struct Count {
    id: Key<Self>,
    stock: i64,
    note: Option<String>,
    version: Revision,
}

#[derive(Model)]
#[model(name = "warehouse.Sheet", table = "warehouse_sheet")]
struct Sheet {
    id: Key<Self>,
    #[column(on_delete=Cascade)]
    count: Ref<Count>,
}

#[derive(Model)]
#[model(name = "warehouse.Observation", table = "warehouse_observation")]
struct Observation {
    id: Key<Self>,
    #[column(on_delete=SetNull)]
    count: Option<Ref<Count>>,
}

#[derive(Model)]
#[model(name = "warehouse.Reservation", table = "warehouse_reservation")]
struct Reservation {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    count: Ref<Count>,
}

pub(super) fn register(app: App) -> App {
    app.model::<Count>()
        .model::<Sheet>()
        .model::<Observation>()
        .model::<Reservation>()
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let all = Count::query().desc(|c| c.stock);
    let v1 = Some(Revision::INITIAL);
    let v2 = Some(Revision::new(2)?);
    let first = tx
        .insert(vec![
            Count::STOCK.set(2),
            Count::NOTE.set(Some("old".into())),
        ])
        .await?
        .id;
    let last = tx
        .insert(vec![
            Count::STOCK.set(7),
            Count::NOTE.set(Some("keep".into())),
        ])
        .await?
        .id;
    let spare = tx.insert(vec![Count::STOCK.set(1)]).await?.id;
    let c = Count::cols();
    let n = tx
        .update_many(
            &all,
            vec![
                (last, v1, vec![c.stock.set_expr(c.stock.expr() - 2)]),
                (first, v1, vec![c.note.set(None), c.stock.set(i64::MAX)]),
                (spare, v1, vec![]),
            ],
        )
        .await?;
    assert_eq!(n, 3);
    let rows = tx.all(&all).await?;
    assert_eq!(rows[0].stock, i64::MAX);
    assert_eq!(rows[0].note, None);
    assert_eq!(rows[1].stock, 5);
    assert_eq!(rows[1].note.as_deref(), Some("keep"));
    assert_eq!(rows[2].stock, 1);
    assert!(rows.iter().all(|r| r.version.get() == 2));
    assert!(matches!(
        tx.savepoint(async |t| t
            .update_many(
                &all,
                vec![
                    (first, v2, vec![c.stock.set(10)]),
                    (last, v1, vec![c.stock.set(11)])
                ]
            )
            .await)
            .await,
        Err(Error::StaleVersion)
    ));
    assert_eq!(tx.get(&all, first).await?.stock, i64::MAX);

    // A version mismatch never discloses the existence of a filtered row.
    let visible = all.refine(c.stock.gt(1));
    assert!(matches!(
        tx.savepoint(async |t| t.delete_many(&visible, &[(first, v1), (spare, v1)]).await)
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        tx.savepoint(async |t| t.delete_many(&all, &[(first, v1)]).await)
            .await,
        Err(Error::StaleVersion)
    ));
    assert!(matches!(
        tx.savepoint(async |t| t.delete_many(&all, &[(first, v2), (first, v2)]).await)
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.savepoint(async |t| t
            .update_many(&all, vec![(last, None, vec![c.stock.set(9)])])
            .await)
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.savepoint(async |t| t.delete_where(&all).await).await,
        Err(Error::Invalid(_))
    ));
    // Restrict must prevent both explicit deletion and cascading side effects.
    tx.insert(vec![Sheet::COUNT.set(Ref::new(first))]).await?;
    let link = tx
        .insert(vec![Observation::COUNT.set(Some(Ref::new(first)))])
        .await?
        .id;
    tx.insert(vec![Reservation::COUNT.set(Ref::new(last))])
        .await?;
    let pair = [(last, v2), (first, v2)];
    assert!(matches!(
        tx.savepoint(async |t| t.delete_many(&visible, &pair).await)
            .await,
        Err(Error::Constraint)
    ));
    assert_eq!(tx.count(&Sheet::query()).await?, 1);
    assert_eq!(tx.count(&all).await?, 3);
    assert_eq!(
        tx.delete_where(&Reservation::filter(|r| r.count.belongs_to(last)))
            .await?,
        1
    );
    assert_eq!(tx.delete_many(&visible, &pair).await?, 2);
    assert_eq!(tx.count(&Sheet::query()).await?, 0);
    assert!(tx.get(&Observation::query(), link).await?.count.is_none());
    assert_eq!(tx.keys(&all).await?, [spare]);
    let newest = tx.insert(vec![Count::STOCK.set(8)]).await?.id;
    tx.commit().await?;
    // Two workers submit the same pair in opposite orders. They can never
    // commit half of each worker's report or both advance the same version.
    let amend = async |reverse: bool, units: i64| -> Result<()> {
        let mut tx = app.transaction().await?;
        let mut edits = vec![
            (spare, v2, vec![c.stock.set(units)]),
            (newest, v1, vec![c.stock.set(9 - units)]),
        ];
        if reverse {
            edits.reverse();
        }
        tx.update_many(&all, edits).await?;
        tx.commit().await
    };
    assert!(matches!(
        tokio::join!(amend(false, 4), amend(true, 5)),
        (Ok(()), Err(Error::StaleVersion)) | (Err(Error::StaleVersion), Ok(()))
    ));

    let mut tx = app.transaction().await?;
    let first = tx.get(&all, spare).await?;
    let second = tx.get(&all, newest).await?;
    assert_eq!((first.version.get(), second.version.get()), (3, 2));
    assert_eq!(first.stock + second.stock, 9);
    assert!(matches!(first.stock, 4 | 5));
    let event = |title: &str| {
        vec![
            Event::REMAINING.set(9),
            Event::USED.set(1),
            Event::LIMIT_PER_PERSON.set(3),
            Event::LABEL.set(title.into()),
        ]
    };
    let a = tx.insert(event("A")).await?.id;
    let b = tx.insert(event("B")).await?.id;
    let e = Event::cols();
    assert_eq!(
        tx.update_many(
            &Event::query(),
            vec![
                (
                    a,
                    None,
                    vec![
                        e.label.set("updated".into()),
                        e.remaining.set_expr(e.remaining.expr() - 3)
                    ]
                ),
                (b, None, vec![e.used.set_expr(e.remaining.expr() + 1)]),
            ]
        )
        .await?,
        2
    );
    let first = tx.get(&Event::query(), a).await?;
    assert_eq!((first.label.as_str(), first.remaining), ("updated", 6));
    assert_eq!(tx.get(&Event::query(), b).await?.used, 10);
    assert_eq!(
        tx.delete_many(&Event::query(), &[(b, None), (a, None)])
            .await?,
        2
    );
    assert_eq!(tx.delete_many(&Event::query(), &[]).await?, 0);
    tx.rollback().await?;
    self_reference(app).await
}

// Changing the active flag on an earlier child must not hide its parent
// from the next SQL chunk. A self-read must never expand the selection.
async fn self_reference(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let folder = || vec![Folder::ACTIVE.set(true), Folder::PRIORITY.set(0)];
    let mid = tx.insert(folder()).await?.id;
    tx.insert_many((0..320).map(|_| folder()).collect()).await?;
    let parent = tx.insert(folder()).await?.id;
    tx.update(
        &Folder::query(),
        mid,
        None,
        vec![Folder::PARENT.set(Some(Ref::new(parent)))],
    )
    .await?;
    tx.insert(vec![
        Folder::PARENT.set(Some(Ref::new(mid))),
        Folder::ACTIVE.set(true),
        Folder::PRIORITY.set(1),
    ])
    .await?;
    let selected = Query::new(
        Filter::related(Folder::PARENT, Folder::ACTIVE.eq(true)).or(Folder::ID.lt(parent)),
    );
    let ids = tx.keys(&selected).await?;
    assert_eq!(ids.len(), 322);
    assert_eq!(
        tx.update_many(
            &selected,
            ids.into_iter()
                .map(|key| (key, None, vec![Folder::ACTIVE.set(false)]))
                .collect()
        )
        .await?,
        322
    );
    assert!(!tx.get(&Folder::query(), parent).await?.active);
    tx.rollback().await
}
