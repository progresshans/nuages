//! Manual candidate only. The runner seeds one private project per engine,
//! then starts a fresh process for each access pattern and loading strategy.
use crate::isolated;
use nuages::{
    data::{FetchMode, measure_queries},
    prelude::*,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, path::PathBuf, time::Instant};

#[path = "../../../../dev/bulk_rss.rs"]
mod rss;

const PARENTS: usize = 512;
const LABEL_BYTES: usize = 4096;
const SAMPLES: usize = 3;

#[derive(Model)]
#[model(name = "peer.Brand", table = "peer_brand")]
struct Brand {
    id: Key<Self>,
    ordinal: i64,
    label: String,
}

#[derive(Model)]
#[model(name = "peer.Product", table = "peer_product")]
struct Product {
    id: Key<Self>,
    position: i64,
    shared: bool,
    #[column(on_delete = Restrict)]
    brand: Ref<Brand>,
}

// Vary the entire field so the unique-target fixture cannot collapse to
// a tiny run of repeated padding on engines that compress long text.
fn label(ordinal: usize) -> String {
    (0..LABEL_BYTES / 64)
        .map(|part| hex::encode(Sha256::digest(format!("{ordinal}:{part}").as_bytes())))
        .collect()
}

async fn seed(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let brands = (0..=PARENTS)
        .map(|n| vec![Brand::ORDINAL.set(n as i64), Brand::LABEL.set(label(n))])
        .collect::<Vec<_>>();
    assert_eq!(tx.insert_many(brands).await?, PARENTS + 1);
    let keys = tx.keys(&Brand::order_by(|b| b.ordinal.asc())).await?;
    assert_eq!(keys.len(), PARENTS + 1);
    for shared in [true, false] {
        // Keep a row beyond the slice to distinguish LIMIT from a full scan.
        let products = (1..=PARENTS + 1)
            .map(|n| {
                vec![
                    Product::POSITION.set(n as i64),
                    Product::SHARED.set(shared),
                    Product::BRAND.set(Ref::new(keys[if shared || n > PARENTS { 0 } else { n }])),
                ]
            })
            .collect::<Vec<_>>();
        assert_eq!(tx.insert_many(products).await?, PARENTS + 1);
    }
    tx.commit().await
}

async fn read(mode: &str, shared: bool, accessed: usize) -> Result<String> {
    let products = Product::filter(|p| p.shared.eq(shared)).order_by(|p| p.position.asc());
    // Consume each requested label in place. Retaining another vector of
    // cloned strings would obscure the memory cost of sharing a target.
    let mut hash = Sha256::new();
    let mut observe = |position: i64, label: &str| {
        assert_eq!(label.len(), LABEL_BYTES);
        hash.update(position.to_be_bytes());
        hash.update(label.as_bytes());
    };
    let limit = PARENTS as u32;
    match mode {
        "single" | "peers" => {
            let policy = if mode == "single" {
                FetchMode::Single
            } else {
                FetchMode::Peers
            };
            let rows = products.fetch_mode(policy).limit(limit).await?;
            assert_eq!(rows.len(), PARENTS);
            for row in rows.iter().take(accessed) {
                let label = row.load(|p| p.brand.label).await?;
                observe(row.position, &label);
            }
        }
        "with" => {
            let rows = products.with(|p| p.brand).limit(limit).await?;
            assert_eq!(rows.len(), PARENTS);
            for row in rows.iter().take(accessed) {
                observe(row.position, &row.brand.label);
            }
        }
        "prefetch" => {
            let rows = products.prefetch(|p| p.brand).limit(limit).await?;
            assert_eq!(rows.len(), PARENTS);
            for row in rows.iter().take(accessed) {
                observe(row.position, &row.brand.label);
            }
        }
        _ => return Err(Error::Invalid("unknown relationship strategy")),
    }
    Ok(hex::encode(hash.finalize()))
}

async fn reader(app: &Application, engine: &str, mode: &str) -> Result<()> {
    let shape = env::var("NUAGES_PEER_SHAPE").expect("target shape");
    let shared = match shape.as_str() {
        "shared" => true,
        "unique" => false,
        _ => return Err(Error::Invalid("unknown target shape")),
    };
    let accessed: usize = env::var("NUAGES_PEER_ACCESSED")
        .expect("access count")
        .parse()
        .map_err(|_| Error::Invalid("access count"))?;
    assert!(accessed == 1 || accessed == PARENTS);
    let snapshot = app.snapshot().await?;
    snapshot
        .run(async {
            // Warm up this connection and verify stable results and statement
            // counts. Each iteration constructs a fresh result-local cohort.
            let mut times = Vec::with_capacity(SAMPLES);
            let mut previous = None;
            for _ in 0..=SAMPLES {
                let start = Instant::now();
                let (result, stats) = measure_queries(read(mode, shared, accessed)).await;
                let elapsed = start.elapsed().as_nanos();
                let result = (result?, stats);
                if let Some(prior) = previous.replace(result.clone()) {
                    assert_eq!(prior, result);
                    times.push(elapsed);
                }
            }
            let (checksum, stats) = previous.ok_or(Error::Internal)?;
            times.sort_unstable();
            let metrics = json!({
                "engine":engine, "mode":mode, "shape":shape, "accessed":accessed,
                "parents":PARENTS, "label_bytes":LABEL_BYTES, "samples":SAMPLES,
                "checksum":checksum, "statements":stats.statements, "fetches":stats.fetches,
                "rows":stats.rows_returned, "binds":stats.bind_count,
                "median_ns":times[SAMPLES/2],
            });
            println!("NUAGES_BULK {metrics}");
            Ok(())
        })
        .await
}

#[tokio::test]
#[ignore = "isolated release candidate only, via dev/workloads.py"]
async fn measure() -> Result<()> {
    let root = PathBuf::from(env::var_os("NUAGES_PEER_ROOT").expect("candidate temporary project"));
    let temp = env::temp_dir().canonicalize()?;
    assert!(root.parent() == Some(temp.as_path()) && root.symlink_metadata()?.is_dir());
    assert!(root.join(".nuages-peer-cost").symlink_metadata()?.is_file());
    let mode = env::var("NUAGES_PEER_MODE").expect("loading strategy");
    let engine = env::var("NUAGES_TEST_ENGINE").expect("candidate engine");
    let app = App::new("Peer reads")
        .api_only()
        .connections(2)
        .model::<Brand>()
        .model::<Product>();
    let app = match engine.as_str() {
        "sqlite" => app.database(Database::sqlite()),
        "pg" | "mysql" => app.database_url(&isolated::database_url()?),
        _ => return Err(Error::Invalid("unknown candidate engine")),
    };
    if mode == "seed" {
        // Only the launcher's marker may exist before the first write.
        assert_eq!(std::fs::read_dir(&root)?.count(), 1);
    } else if engine == "sqlite" {
        assert!(root.join(".local").symlink_metadata()?.is_dir());
        assert!(
            root.join(".local/nuages.sqlite3")
                .symlink_metadata()?
                .is_file()
        );
    }
    let project = app.project(&root)?;
    if mode == "seed" {
        project.migrations().make()?;
        project.migration_command("apply").await?;
    }
    let app = project.start().await?;
    if mode == "seed" {
        let result = seed(&app).await;
        app.close().await;
        result?;
        let metrics =
            json!({"engine":engine, "mode":mode, "parents":PARENTS, "label_bytes":LABEL_BYTES});
        println!("NUAGES_BULK {metrics}");
    } else {
        let result = reader(&app, &engine, &mode).await;
        app.close().await;
        result?;
        rss::report()?;
    }
    Ok(())
}
