//! Opt-in, optimized, two-hop reads. Run with dev/deferred_paths.py.
//! No changes to the public model ABI or to the normal test matrix.
#![cfg(all(target_os = "linux", feature = "sqlite"))]

#[path = "../tests/support/isolated.rs"]
mod isolated;
#[path = "../../../dev/bulk_rss.rs"]
mod rss;

use nuages::{data::measure_queries, prelude::*};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, future::IntoFuture, path::PathBuf, time::Instant};

const PARENTS: usize = 512;
const WIDTH: usize = 4096;
const SAMPLES: usize = 7;

#[derive(Model)]
#[model(name = "access.Shelf", table = "access_shelf")]
struct Shelf {
    id: Key<Self>,
    name: String,
}

#[derive(Model)]
#[model(name = "access.Category", table = "access_category")]
struct Category {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    shelf: Ref<Shelf>,
}

#[derive(Model)]
#[model(name = "access.Product", table = "access_product")]
struct Product {
    id: Key<Self>,
    position: i64,
    shared: bool,
    #[column(on_delete=Restrict)]
    category: Ref<Category>,
}

async fn seed(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let shelves = (0..=PARENTS)
        .map(|n| {
            let text: String = (0..WIDTH / 64)
                .map(|part| hex::encode(Sha256::digest(format!("{n}:{part}").as_bytes())))
                .collect();
            vec![Shelf::NAME.set(text)]
        })
        .collect();
    assert_eq!(tx.insert_many(shelves).await?, PARENTS + 1);
    let shelves = tx.keys(&Shelf::order_by(|s| s.id.asc())).await?;
    let categories = shelves
        .into_iter()
        .map(|s| vec![Category::SHELF.set(Ref::new(s))])
        .collect();
    assert_eq!(tx.insert_many(categories).await?, PARENTS + 1);
    let keys = tx.keys(&Category::order_by(|c| c.id.asc())).await?;
    for shared in [true, false] {
        let rows = (1..=PARENTS)
            .map(|n| {
                vec![
                    Product::POSITION.set(n as i64),
                    Product::SHARED.set(shared),
                    Product::CATEGORY.set(Ref::new(keys[if shared { 0 } else { n }])),
                ]
            })
            .collect();
        assert_eq!(tx.insert_many(rows).await?, PARENTS);
    }
    tx.commit().await
}

// A borrowed field view, with a single deferred leaf. No Box, cache, eager
// query, or copied target strings. A wider generated layout can cost more.
#[derive(Clone, Copy)]
struct Leaf<F>(F);

impl<F, Fut: Future> IntoFuture for Leaf<F>
where
    F: FnOnce() -> Fut,
{
    type Output = Fut::Output;
    type IntoFuture = Fut;
    fn into_future(self) -> Fut {
        (self.0)()
    }
}

struct Fields<F> {
    category: CategoryFields<F>,
}
struct CategoryFields<F> {
    shelf: ShelfFields<F>,
}
struct ShelfFields<F> {
    name: Leaf<F>,
}

struct CategoryPath<'a>(&'a Product);
struct ShelfPath<'a>(&'a Product);
impl Product {
    fn category(&self) -> CategoryPath<'_> {
        CategoryPath(self)
    }
}
impl<'a> CategoryPath<'a> {
    fn shelf(self) -> ShelfPath<'a> {
        ShelfPath(self.0)
    }
}
impl ShelfPath<'_> {
    fn name(self) -> impl Future<Output = Result<String>> {
        self.0.load(|p| p.category.shelf.name)
    }
}

async fn read(mode: &str, shared: bool, accessed: usize) -> Result<(String, usize)> {
    let query = Product::filter(|p| p.shared.eq(shared)).order_by(|p| p.position.asc());
    let mut hash = Sha256::new();
    let mut consume = |position: i64, name: &str| {
        assert_eq!(name.len(), WIDTH);
        hash.update(position.to_be_bytes());
        hash.update(name.as_bytes());
    };
    let mut extra = 0;
    let limit = PARENTS as u32;
    match mode {
        "values" => {
            let rows = query
                .values(|p| (p.position, p.category.shelf.name))
                .limit(limit)
                .await?;
            assert_eq!(rows.len(), PARENTS);
            for (position, name) in rows.iter().take(accessed) {
                consume(*position, name);
            }
        }
        "with" => {
            let rows = query.with(|p| p.category.shelf).limit(limit).await?;
            assert_eq!(rows.len(), PARENTS);
            for p in rows.iter().take(accessed) {
                consume(p.position, &p.category.shelf.name);
            }
        }
        "field" | "load" | "method" => {
            let rows = query.limit(limit).await?;
            assert_eq!(rows.len(), PARENTS);
            if mode == "field" {
                // Include the cost of preparing fields even on rows that
                // the caller never visits. No SQL until the final await.
                let views: Vec<_> = rows
                    .iter()
                    .map(|row| Fields {
                        category: CategoryFields {
                            shelf: ShelfFields {
                                name: Leaf(move || row.load(|p| p.category.shelf.name)),
                            },
                        },
                    })
                    .collect();
                extra = size_of_val(views.as_slice());
                for (original, p) in rows.iter().zip(&views).take(accessed) {
                    let name = p.category.shelf.name.await?;
                    consume(original.position, &name);
                }
            } else {
                for p in rows.iter().take(accessed) {
                    let name = if mode == "method" {
                        p.category().shelf().name().await?
                    } else {
                        p.load(|p| p.category.shelf.name).await?
                    };
                    consume(p.position, &name);
                }
            }
        }
        _ => return Err(Error::Invalid("strategy")),
    }
    Ok((hex::encode(hash.finalize()), extra))
}

async fn reader(app: &Application, engine: &str, mode: &str) -> Result<()> {
    let shape = env::var("NUAGES_PEER_SHAPE").expect("shape");
    let shared = match shape.as_str() {
        "shared" => true,
        "unique" => false,
        _ => return Err(Error::Invalid("shape")),
    };
    let accessed: usize = env::var("NUAGES_PEER_ACCESSED")
        .expect("accesses")
        .parse()
        .unwrap();
    assert!(accessed == 1 || accessed == PARENTS);
    app.snapshot()
        .await?
        .run(async {
            let mut ns = Vec::with_capacity(SAMPLES);
            let mut previous = None;
            for _ in 0..=SAMPLES {
                let start = Instant::now();
                let (value, stats) = measure_queries(read(mode, shared, accessed)).await;
                let elapsed = start.elapsed().as_nanos();
                let observation = (value?, stats);
                if let Some(last) = previous.replace(observation.clone()) {
                    assert_eq!(last, observation);
                    ns.push(elapsed);
                }
            }
            ns.sort_unstable();
            let ((checksum, extra), stats) = previous.unwrap();
            let output = json!({"engine":engine,"mode":mode,"shape":shape,"accessed":accessed,
            "parents":PARENTS,"label_bytes":WIDTH,"samples":ns.len(),
            "checksum":checksum,"statements":stats.statements,"fetches":stats.fetches,
            "rows":stats.rows_returned,"binds":stats.bind_count,"median_ns":ns[SAMPLES/2],
            "extra":extra,"row_size":size_of::<Product>()});
            println!("NUAGES_BULK {output}");
            Ok(())
        })
        .await
}

#[tokio::test]
#[ignore = "dev/deferred_paths.py runs this against isolated fixtures only"]
async fn measure() -> Result<()> {
    let root = PathBuf::from(env::var_os("NUAGES_PEER_ROOT").expect("temporary project"));
    let temp = env::temp_dir().canonicalize()?;
    assert!(root.parent() == Some(temp.as_path()) && root.symlink_metadata()?.is_dir());
    assert!(root.join(".nuages-peer-cost").symlink_metadata()?.is_file());
    let mode = env::var("NUAGES_PEER_MODE").expect("strategy");
    let engine = env::var("NUAGES_TEST_ENGINE").expect("engine");
    let app = App::new("Deferred paths")
        .api_only()
        .connections(2)
        .model::<Shelf>()
        .model::<Category>()
        .model::<Product>();
    let app = match engine.as_str() {
        "sqlite" => app.database(Database::sqlite()),
        "pg" | "mysql" => app.database_url(&isolated::database_url()?),
        _ => return Err(Error::Invalid("engine")),
    };
    if mode == "seed" {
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
        seed(&app).await?;
        let metrics = json!({"engine":engine,"mode":mode,"parents":PARENTS,"label_bytes":WIDTH});
        println!("NUAGES_BULK {metrics}");
    } else {
        reader(&app, &engine, &mode).await?;
        rss::report()?;
    }
    app.close().await;
    Ok(())
}
