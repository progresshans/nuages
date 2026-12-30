//! A single business key under a UUID scope. The same input code can
//! designate an update in one depot and a new stock record in another.
use super::Depot;
use nuages::{data::measure_queries, prelude::*};

#[derive(Model)]
#[model(name = "stock.Stock", table = "stock_inventory", scope = depot, unique(depot, code))]
pub(super) struct Stock {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    depot: UuidRef<Depot>,
    #[column(max_len = 32)]
    code: String,
    #[column(default = 12)]
    units: i64,
    note: Option<String>,
}

fn code(i: usize) -> String {
    format!("sku-{i:03}")
}

pub(super) async fn exercise(
    app: &Application,
    local: UuidKey<Depot>,
    other: UuidKey<Depot>,
) -> Result<()> {
    let c = Stock::cols();
    let ordered = Stock::order_by_expr(c.code.asc());
    let mut tx = app.transaction().await?;
    tx.scope(other)?;
    let mut foreign_ids = Vec::new();
    for i in [7, 12] {
        let item = tx
            .insert(vec![c.code.set(code(i)), c.units.set(900 + i as i64)])
            .await?;
        foreign_ids.push(item.id);
    }
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    tx.scope(local)?;
    let saved = tx
        .insert(vec![
            c.code.set(code(7)),
            c.units.set(2),
            c.note.set(Some("reserved".into())),
        ])
        .await?;
    // Only code 7 already exists here. Code 12 is new despite the match
    // in the other depot. Keep setup and verification outside the count.
    let shipment = || {
        (0..20)
            .rev()
            .map(|i| vec![c.code.set(code(i)), c.units.set(100 + i as i64)])
            .collect()
    };
    let (result, stats) =
        measure_queries(tx.insert_many_on_conflict(shipment(), c.code, OnConflict::Update)).await;
    assert_eq!(result?, 20);
    if std::env::var("NUAGES_TEST_ENGINE").as_deref() == Ok("mysql") {
        assert!((1..=4).contains(&stats.statements), "{stats:?}");
    } else {
        assert_eq!(stats.statements, 1);
    }
    let first = tx.all(&ordered).await?;
    assert_eq!(first.len(), 20);
    assert_eq!(first[7].id, saved.id);
    for (i, item) in first.iter().enumerate() {
        assert_eq!(item.code, code(i));
        assert_eq!(item.units, 100 + i as i64);
        assert_eq!(item.note.as_deref(), (i == 7).then_some("reserved"));
    }
    // Every row is unchanged on the second pass. Update still counts it.
    assert_eq!(
        tx.insert_many_on_conflict(shipment(), c.code, OnConflict::Update)
            .await?,
        20
    );

    // Cross a statement boundary. New rows use the database's unit
    // default. Ignore must preserve both columns on all previous rows.
    let arrivals = (0..321)
        .map(|i| vec![c.note.set(Some("incoming".into())), c.code.set(code(i))])
        .collect();
    assert_eq!(
        tx.insert_many_on_conflict(arrivals, c.code, OnConflict::Ignore)
            .await?,
        301
    );
    // A missing assignment and an explicit NULL have different meanings.
    let corrections = vec![
        vec![c.code.set(code(20)), c.note.set(None)],
        vec![c.units.set(8), c.code.set(code(21))],
        vec![c.note.set(Some("incoming".into())), c.code.set(code(321))],
    ];
    assert_eq!(
        tx.insert_many_on_conflict(corrections, c.code, OnConflict::Update)
            .await?,
        3
    );
    tx.commit().await?;

    let mut read = app.snapshot().await?;
    read.scope(local)?;
    let rows = read.all(&ordered).await?;
    assert_eq!(rows.len(), 322);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row.depot.id(), local);
        assert_eq!(row.code, code(i));
        let expected = match i {
            0..20 => {
                assert_eq!(row.id, first[i].id);
                (first[i].units, first[i].note.as_deref())
            }
            20 => (12, None),
            21 => (8, Some("incoming")),
            _ => (12, Some("incoming")),
        };
        assert_eq!((row.units, row.note.as_deref()), expected, "entry {i}");
    }
    read.commit().await?;

    let mut read = app.snapshot().await?;
    read.scope(other)?;
    let rows = read.all(&ordered).await?;
    assert_eq!(rows.len(), 2);
    for ((row, id), i) in rows.iter().zip(foreign_ids).zip([7, 12]) {
        assert_eq!(row.id, id);
        assert_eq!(row.depot.id(), other);
        assert_eq!(row.code, code(i));
        assert_eq!(row.units, 900 + i as i64);
        assert_eq!(row.note, None);
    }
    read.commit().await
}
