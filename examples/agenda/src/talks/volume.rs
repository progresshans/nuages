//! Opt-in measurement. The launcher seeds a single SQLite database, then
//! starts a fresh process per read mode so a previous peak cannot carry over.
use super::*;
use nuages::Application;
use serde_json::json;
use std::{env, future::ready, path::PathBuf, time::Instant};
mod directory;
#[cfg(target_os = "linux")]
#[path = "../../../../dev/bulk_rss.rs"]
mod rss;

const STAFF: &str = "volume_editor";
const PAGE: u32 = 512;

// Price desc, ID asc. The same price spans multiple cursor pages.
fn cents(rows: i64, id: i64) -> i64 {
    1200 + (rows - id) / 1024
}

async fn seed(app: &Application, rows: i64) -> Result<nuages::Client> {
    let editor = app.test_user(STAFF).await?;
    app.auth()?
        .provision_staff(editor.id(), "event_team", "agenda.manage")
        .await?;
    let mut client = editor.login().await?;
    let event = client
        .post_json(
            "/api/events/",
            json!({
                "title":"Open source engineering conference", "room":"Hall A",
                "track":"engineering", "approved":true
            }),
        )
        .await?
        .expect_status(201)
        .json()?;
    let event: Key<Event> = event["id"].as_str().ok_or(Error::Storage)?.parse()?;
    assert_eq!(event.get(), 1);
    let mut tx = app.transaction().await?;
    let t = Talk::cols();
    for first in (1..=rows).step_by(1024) {
        let last = rows.min(first + 1023);
        let mut batch = Vec::with_capacity((last - first + 1) as usize);
        for id in first..=last {
            batch.push(vec![
                t.event.set(Ref::new(event)),
                t.title.set(format!(
                    "Session {id}: Designing and operating a distributed conference check-in service for multiple venues"
                )),
                t.track.set("distributed-systems-and-operations".into()),
                t.price_usd.set(Usd::from_scaled(cents(rows, id))?),
                t.capacity.set(240),
                t.remaining.set(240),
            ]);
        }
        assert_eq!(tx.insert_many(batch).await?, (last - first + 1) as usize);
    }
    tx.commit().await?;
    Ok(client)
}

async fn read(app: &Application, rows: i64, mode: &str) -> Result<(u64, u128)> {
    let staff = app
        .auth()?
        .find_user(STAFF)
        .await?
        .key_for::<User>()
        .ok_or(Error::Forbidden)?;
    let snapshot = app.snapshot_for(staff).await?;
    let acquired = Instant::now();
    let mut tx = management(snapshot)?;
    let query = directory_query(Key::new(1)?, None, None)?;
    let narrow = query.project_with(|t| (t.id, t.price_usd));
    let mut n = 0_i64;
    let mut checksum = 0_u64;
    let mut observe = |id: Key<Talk>, price: Usd| {
        n += 1;
        assert_eq!(id.get(), n);
        assert_eq!(price.scaled(), cents(rows, n));
        checksum += id.get() as u64;
    };
    match mode {
        "all" => {
            for talk in tx.all(&query).await? {
                observe(talk.id, talk.price_usd);
            }
        }
        "project-all" => {
            for (id, price) in narrow.all(&mut tx).await? {
                observe(id, price);
            }
        }
        "stream" => {
            let count = tx
                .stream(&query, |talk| {
                    observe(talk.id, talk.price_usd);
                    ready(Ok(()))
                })
                .await?;
            assert_eq!(count, rows as u64);
        }
        "project" => {
            let count = narrow
                .stream(&mut tx, |(id, price)| {
                    observe(id, price);
                    ready(Ok(()))
                })
                .await?;
            assert_eq!(count, rows as u64);
        }
        "cursor" => {
            let key = CursorKey::generate()?;
            let mut token = None;
            loop {
                let page = narrow
                    .cursor_page(&mut tx, &key, token.as_deref(), PAGE)
                    .await?;
                assert!(!page.items.is_empty() && page.items.len() <= PAGE as usize);
                for (id, price) in page.items {
                    observe(id, price);
                }
                token = page.next;
                if token.is_none() {
                    break;
                }
            }
        }
        _ => return Err(Error::Invalid("bulk read mode")),
    }
    assert_eq!(n, rows);
    tx.commit().await?;
    Ok((checksum, acquired.elapsed().as_nanos()))
}

#[tokio::test]
#[ignore = "run via dev/bulk on its disposable SQLite project"]
async fn measure() -> Result<()> {
    let root = PathBuf::from(env::var_os("NUAGES_BULK_ROOT").expect("NUAGES_BULK_ROOT"));
    let marker = root.join(".nuages-bulk");
    assert!(root.is_absolute() && !root.is_symlink() && marker.is_file() && !marker.is_symlink());
    let rows = env::var("NUAGES_BULK_ROWS")
        .expect("NUAGES_BULK_ROWS")
        .parse::<u32>()
        .expect("row count");
    assert!(rows > 0);
    let mode = env::var("NUAGES_BULK_MODE").expect("NUAGES_BULK_MODE");
    if mode == "seed" {
        assert!(!root.join("migrations").try_exists()? && !root.join(".local").try_exists()?);
    }
    let project = crate::app().database(Database::sqlite()).project(root)?;
    if mode == "seed" {
        project.migration_command("make").await?;
        project.migration_command("apply").await?;
        let app = project.start().await?;
        let result = seed(&app, i64::from(rows)).await.map(drop);
        app.close().await;
        return result;
    }
    let app = project.start().await?;
    let result = read(&app, i64::from(rows), &mode).await;
    app.close().await;
    let (checksum, snapshot_ns) = result?;
    println!("NUAGES_BULK rows={rows} checksum={checksum} snapshot_ns={snapshot_ns}");
    #[cfg(target_os = "linux")]
    rss::report()?;
    Ok(())
}
