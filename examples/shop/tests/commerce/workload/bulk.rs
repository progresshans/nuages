//! Measure only the targeted batch, with one transaction and a fixed catalog
//! per sample. Verify stored outcomes independently of driver row counters.
use std::time::Instant;

use nuages::{
    data::{QueryStats, measure_queries},
    prelude::*,
};
use shop_app::models::{Organization, Product};

use super::{Fixture, PRODUCTS, RUNS, product};

const OVERLAPS: [usize; 4] = [0, 1, PRODUCTS / 2, PRODUCTS];
const MODES: [OnConflict; 2] = [OnConflict::Ignore, OnConflict::Update];

fn operation(mode: OnConflict) -> &'static str {
    match mode {
        OnConflict::Ignore => "bulk_ignore",
        OnConflict::Update => "bulk_update",
    }
}

struct Sample {
    stats: QueryStats,
    micros: u128,
}

#[derive(Default, PartialEq, Eq)]
struct Outcome {
    inserted: usize,
    updated: usize,
    ignored: usize,
}

fn same(a: &Product, b: &Product) -> bool {
    a.id == b.id
        && a.organization == b.organization
        && a.code == b.code
        && a.name == b.name
        && a.category == b.category
        && a.currency == b.currency
        && a.price_minor == b.price_minor
        && a.stock == b.stock
}

// The write fixture deliberately changes every matched product for Update.
// A successful Ignore must keep all stored fields, including the category.
fn verify(
    original: &[Product],
    current: &[Product],
    codes: &[String],
    mode: OnConflict,
) -> Result<Outcome> {
    let mut outcome = Outcome::default();
    for before in original {
        let row = current
            .iter()
            .find(|row| row.id == before.id)
            .ok_or(Error::Storage)?;
        let matched = codes.contains(&before.code);
        assert!(row.code == before.code && row.organization == before.organization);
        if !matched || mode == OnConflict::Ignore {
            assert!(same(row, before), "unrelated or ignored product changed");
            outcome.ignored += usize::from(matched);
        } else {
            assert!(!same(row, before), "expected changed product values");
            outcome.updated += 1;
        }
    }
    for (index, code) in codes.iter().enumerate() {
        let row = current
            .iter()
            .find(|row| row.code == *code)
            .ok_or(Error::Storage)?;
        let inserted = original.iter().all(|before| before.id != row.id);
        outcome.inserted += usize::from(inserted);
        if inserted || mode == OnConflict::Update {
            assert!(
                row.organization == original[0].organization
                    && row.name == *code
                    && row.category.is_none()
                    && row.currency == "KRW"
                    && row.price_minor == 10_000 + index as i64
                    && row.stock == 500 + index as i64,
                "batch stored unexpected product values"
            );
        }
    }
    assert_eq!(current.len(), original.len() + outcome.inserted);
    Ok(outcome)
}

fn report(engine: &str, mode: OnConflict, outcome: &Outcome, samples: &[Sample]) {
    let n = samples.len();
    assert_eq!(n, RUNS - 1);
    let median = |get: fn(&Sample) -> u128| {
        let mut values: Vec<_> = samples.iter().map(get).collect();
        values.sort_unstable();
        values[n / 2]
    };
    let operation = operation(mode);
    let conflicts = outcome.updated + outcome.ignored;
    println!(
        "shop engine={engine} operation={operation} size={PRODUCTS} conflicts={conflicts} n={n} inserted={} updated={} ignored={} statements_min={} statements_median={} statements_max={} fetches_median={} returned_median={} affected_median={} binds_median={} largest_statement_binds={} latency_median_us={}",
        outcome.inserted,
        outcome.updated,
        outcome.ignored,
        samples.iter().map(|s| s.stats.statements).min().unwrap(),
        median(|s| s.stats.statements.into()),
        samples.iter().map(|s| s.stats.statements).max().unwrap(),
        median(|s| s.stats.fetches.into()),
        median(|s| s.stats.rows_returned.into()),
        median(|s| s.stats.rows_affected.into()),
        median(|s| s.stats.bind_count.into()),
        samples
            .iter()
            .map(|s| s.stats.max_bind_count)
            .max()
            .unwrap(),
        median(|s| s.micros),
    );
}

pub(super) async fn compare(app: &Application, f: &Fixture, engine: &str) -> Result<()> {
    let products = Product::query().order_by(Product::ID.asc());
    let mut tx = f.tx(app).await?;
    let original = tx.all(&products).await?;
    assert_eq!(original.len(), PRODUCTS);
    tx.rollback().await?;

    for conflicts in OVERLAPS {
        let codes: Vec<_> = original
            .iter()
            .enumerate()
            .map(|(index, row)| {
                if index < conflicts {
                    row.code.clone()
                } else {
                    format!("IMPORT-{index}")
                }
            })
            .collect();
        let mut cases = MODES.map(|mode| (mode, Outcome::default(), Vec::new()));
        for round in 0..RUNS {
            // Alternate modes and rotate the first conflict within the batch.
            cases.reverse();
            for (mode, observed, samples) in &mut cases {
                let mut tx = f.tx(app).await?;
                let mut rows: Vec<_> = codes
                    .iter()
                    .enumerate()
                    .map(|(i, code)| product(code, 500 + i as i64, 10_000 + i as i64, "KRW"))
                    .collect();
                rows.rotate_left(round % PRODUCTS);
                let started = Instant::now();
                let (count, stats) =
                    measure_queries(tx.insert_many_on_conflict(rows, Product::CODE, *mode)).await;
                let micros = started.elapsed().as_micros();
                let count = count?;
                assert!(stats.statements > 0);
                let current = tx.all(&products).await?;
                let outcome = verify(&original, &current, &codes, *mode)?;
                assert_eq!(outcome.inserted, PRODUCTS - conflicts);
                assert_eq!(outcome.updated + outcome.ignored, conflicts);
                assert_eq!(count, outcome.inserted + outcome.updated);
                tx.rollback().await?;
                if round == 0 {
                    *observed = outcome;
                } else {
                    assert!(
                        outcome == *observed,
                        "bulk outcomes varied across repetitions"
                    );
                    samples.push(Sample { stats, micros });
                }
            }
        }
        for (mode, outcome, samples) in cases {
            report(engine, mode, &outcome, &samples);
        }
    }
    let mut tx = f.tx(app).await?;
    let restored = tx.all(&products).await?;
    assert_eq!(restored.len(), original.len());
    assert!(restored.iter().zip(&original).all(|(a, b)| same(a, b)));
    tx.rollback().await?;
    check_other_key(app, f, engine).await
}

// Shop's live catalog has one business identity. Only this isolated workload
// registers an importer with an additional independent supplier code.
#[derive(Model)]
#[model(name = "shop.ImportItem", table = "shop_workload_import", scope = organization,
        unique(organization, code), unique(organization, supplier_code))]
pub(super) struct ImportItem {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    organization: Ref<Organization>,
    code: i64,
    supplier_code: i64,
    #[column(default = 0)]
    stock: i64,
}

async fn check_other_key(app: &Application, f: &Fixture, engine: &str) -> Result<()> {
    let mut tx = f.tx(app).await?;
    let row = |code, supplier, stock| {
        vec![
            ImportItem::CODE.set(code),
            ImportItem::SUPPLIER_CODE.set(supplier),
            ImportItem::STOCK.set(stock),
        ]
    };
    let first = tx.insert(row(1, 11, 5)).await?;
    let second = tx.insert(row(2, 22, 6)).await?;
    let items = ImportItem::query().order_by(ImportItem::CODE.asc());
    let preserved = |rows: &[ImportItem]| {
        rows.len() >= 2
            && rows.iter().zip([&first, &second]).all(|(a, b)| {
                a.id == b.id
                    && a.organization == b.organization
                    && a.code == b.code
                    && a.supplier_code == b.supplier_code
                    && a.stock == b.stock
            })
    };
    let mut attempts = Vec::new();
    for mode in MODES {
        // Omitting the defaulted stock forces a later SQL group. Code 4 is
        // new but supplier code 22 belongs to a different row. Neither mode
        // may accept this as a hit on the requested key or keep code 3.
        let rows = vec![
            row(1, 11, 100),
            row(3, 33, 7),
            vec![ImportItem::CODE.set(4), ImportItem::SUPPLIER_CODE.set(22)],
        ];
        let started = Instant::now();
        let (error, stats) =
            measure_queries(tx.insert_many_on_conflict(rows, ImportItem::CODE, mode)).await;
        let micros = started.elapsed().as_micros();
        assert!(matches!(error, Err(Error::Duplicate)));
        assert!(stats.statements > 0);
        let existing = tx.all(&items).await?;
        assert!(existing.len() == 2 && preserved(&existing));
        attempts.push((mode, stats.statements, existing.len(), micros));
    }
    // Reuse both unique keys from the rolled-back insert with a different stock count.
    // The outer transaction must still be committable after either error.
    let last = tx.insert(row(3, 33, 8)).await?;
    tx.commit().await?;
    let mut tx = f.tx(app).await?;
    let committed = tx.all(&items).await?;
    assert!(committed.len() == 3 && preserved(&committed));
    assert!(
        committed[2].id == last.id
            && committed[2].organization == first.organization
            && committed[2].code == 3
            && committed[2].supplier_code == 33
            && committed[2].stock == 8
    );
    tx.rollback().await?;
    for (mode, statements, restored, micros) in attempts {
        println!(
            "shop engine={engine} operation=bulk_rollback mode={} size=3 n=1 statements={statements} restored={restored} committed={} error=duplicate latency_us={micros}",
            operation(mode),
            committed.len()
        );
    }
    Ok(())
}
