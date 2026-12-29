//! Each invocation of dev/bulk runs one mode in a fresh test process.
//! Keep validation constant-space even for a full traversal.
use super::*;
#[cfg(target_os = "linux")]
#[path = "../../../../../dev/bulk_rss.rs"]
mod rss;
use std::{env, fs, future::ready, io::ErrorKind, path::PathBuf, time::Instant};

fn balance(i: i64) -> i64 {
    [0, 5, 3, 4][(i % 4) as usize]
}

async fn seed(app: &Application, n: i64) -> Result<()> {
    let keeper = app.test_user("keeper").await?;
    app.auth()?
        .provision_staff(keeper.id(), "keepers", "supply.manage")
        .await?;
    // Load a historical series ending at the current stock of the authorized SKU.
    let product = keeper
        .login()
        .await?
        .post_json(
            "/api/inventory/",
            json!({"sku":"BULK","name":"Supply","on_hand":balance(n).to_string(),"reorder_at":"1"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(product["id"], "1");
    let product = Ref::new(Key::<Product>::new(1)?);
    let mut tx = app.transaction().await?;
    let m = Movement::cols();
    // Consecutive groups deliberately straddle the 512-row cursor boundary.
    const GROUP: usize = 257;
    for (tick, start) in (1..=n).step_by(GROUP).enumerate() {
        let time: UtcDateTime = format!(
            "2024-01-01T00:00:{:02}.{:06}Z",
            tick / 1_000_000,
            tick % 1_000_000
        )
        .parse()?;
        let end = (start + GROUP as i64).min(n + 1);
        let batch = (start..end)
            .map(|i| {
                vec![
                    m.product.set(product),
                    m.recorded_at.set(time),
                    m.delta.set(balance(i) - balance(i - 1)),
                    m.balance.set(balance(i)),
                ]
            })
            .collect();
        assert_eq!(tx.insert_many(batch).await?, (end - start) as usize);
    }
    tx.commit().await
}

#[derive(Default)]
struct Checked {
    rows: i64,
    checksum: i128,
}

impl Checked {
    fn visit(&mut self, id: Key<Movement>, delta: i64, stock: i64) {
        self.rows += 1;
        let i = self.rows;
        assert_eq!(id.get(), i);
        assert_eq!(delta, balance(i) - balance(i - 1));
        assert_eq!(stock, balance(i));
        self.checksum += i128::from(id.get());
    }
}

async fn read(app: &Application, n: i64, mode: &str) -> Result<()> {
    let product = Key::<Product>::new(1)?;
    let query = movements(product);
    let m = Movement::cols();
    let projection = query.project((m.id, m.delta, m.balance));
    let mut tx = app.snapshot().await?;
    let acquired = Instant::now();
    let mut checked = Checked::default();
    match mode {
        "all" => {
            for row in tx.all(&query).await? {
                assert_eq!(row.product.id(), product);
                checked.visit(row.id, row.delta, row.balance);
            }
        }
        "project-all" => {
            for (id, delta, stock) in projection.all(&mut tx).await? {
                checked.visit(id, delta, stock);
            }
        }
        "stream" => {
            let count = tx
                .stream(&query, |row| {
                    assert_eq!(row.product.id(), product);
                    checked.visit(row.id, row.delta, row.balance);
                    ready(Ok(()))
                })
                .await?;
            assert_eq!(count, n as u64);
        }
        "project" => {
            let count = projection
                .stream(&mut tx, |(id, delta, stock)| {
                    checked.visit(id, delta, stock);
                    ready(Ok(()))
                })
                .await?;
            assert_eq!(count, n as u64);
        }
        "cursor" => {
            let key = CursorKey::generate()?;
            let mut token = None;
            loop {
                let page = projection
                    .cursor_page(&mut tx, &key, token.as_deref(), 512)
                    .await?;
                assert!(!page.items.is_empty());
                for (id, delta, stock) in page.items {
                    checked.visit(id, delta, stock);
                }
                token = page.next;
                assert_eq!(token.is_some(), checked.rows < n);
                if token.is_none() {
                    break;
                }
            }
        }
        "window" => {
            let history = query
                .project((m.id, m.recorded_at, m.delta, m.balance))
                .window_by(
                    m.product,
                    (
                        m.delta.sum().over(Rows::running()),
                        m.delta.avg().over(Rows::preceding(2)),
                        m.balance.lag(1),
                        m.balance.lead(1),
                        Ranking::RowNumber,
                    ),
                );
            let count = history
                .stream(&mut tx, |row| {
                    let (id, _, delta, stock) = row.value;
                    let (running, mean, previous, next, position) = row.computed;
                    assert_eq!(row.partition.id(), product);
                    checked.visit(id, delta, stock);
                    let i = checked.rows;
                    assert_eq!(position, i);
                    assert_eq!(running, Some(balance(i)));
                    let mean = mean.unwrap();
                    assert_eq!(mean.scale(), 0);
                    assert_eq!(mean.count(), i.min(3));
                    assert_eq!(
                        mean.sum_units(),
                        i128::from(balance(i) - balance((i - 3).max(0)))
                    );
                    assert_eq!(previous, (i > 1).then(|| balance(i - 1)));
                    assert_eq!(next, (i < n).then(|| balance(i + 1)));
                    ready(Ok(()))
                })
                .await?;
            assert_eq!(count, n as u64);
        }
        _ => return Err(Error::Invalid("NUAGES_BULK_MODE")),
    }
    tx.commit().await?;
    let snapshot_ns = acquired.elapsed().as_nanos();
    assert_eq!(checked.rows, n);
    assert_eq!(checked.checksum, i128::from(n) * i128::from(n + 1) / 2);
    println!(
        "NUAGES_BULK rows={n} checksum={} snapshot_ns={snapshot_ns}",
        checked.checksum
    );
    Ok(())
}

#[tokio::test]
#[ignore = "run dev/bulk in a fresh temporary project"]
async fn measure() -> Result<()> {
    let root =
        PathBuf::from(env::var_os("NUAGES_BULK_ROOT").ok_or(Error::Invalid("NUAGES_BULK_ROOT"))?);
    assert!(root.is_absolute() && root.symlink_metadata()?.is_dir());
    assert!(root.join(".nuages-bulk").symlink_metadata()?.is_file());
    let n = env::var("NUAGES_BULK_ROWS")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|n| *n > 0)
        .ok_or(Error::Invalid("NUAGES_BULK_ROWS"))?;
    let mode = env::var("NUAGES_BULK_MODE").map_err(|_| Error::Invalid("NUAGES_BULK_MODE"))?;
    let project = crate::app()
        .database(Database::sqlite())
        .connections(1)
        .project(&root)?;
    if mode == "seed" {
        for dir in [".local", "migrations"] {
            assert!(
                fs::symlink_metadata(root.join(dir))
                    .is_err_and(|e| e.kind() == ErrorKind::NotFound)
            );
        }
        project.migrations().make()?;
        project.migration_command("apply").await?;
    } else {
        let db = project.database_path().ok_or(Error::Internal)?;
        assert!(
            db.symlink_metadata()?.is_file()
                && db.canonicalize()?.starts_with(root.canonicalize()?)
        );
    }
    let app = project.start().await?;
    let outcome = if mode == "seed" {
        seed(&app, i64::from(n)).await
    } else {
        read(&app, i64::from(n), &mode).await
    };
    app.close().await;
    #[cfg(target_os = "linux")]
    if mode != "seed" {
        rss::report()?;
    }
    outcome
}
