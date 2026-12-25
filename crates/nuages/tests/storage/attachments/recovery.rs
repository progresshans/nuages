use nuages::{Client, Project, Result};
use serde_json::Value;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

/// Lose the mandatory audit *after* the new objects have been written and
/// old ones retired in the DB. Neither links nor revision may change.
pub(super) async fn rollback(
    project: &Project,
    editor: &mut Client,
    path: &str,
    prior: &Value,
) -> Result<()> {
    let options = SqliteConnectOptions::new().filename(project.database_path().unwrap());
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query(
        "CREATE TRIGGER reject_new_files BEFORE INSERT ON nuages_audit
        WHEN NEW.action='files.set' BEGIN SELECT RAISE(ABORT,'disk temporarily unavailable'); END",
    )
    .execute(&pool)
    .await?;
    editor
        .upload_files(
            path,
            2,
            &[
                ("poster", "another.txt", b"change"),
                ("documents", "next.txt", b"form C"),
            ],
        )
        .await?
        .expect_status(500);
    sqlx::query("DROP TRIGGER reject_new_files")
        .execute(&pool)
        .await?;
    assert_eq!(editor.get(path).await?.json()?, *prior);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nuages_attachment")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 3);
    pool.close().await;
    Ok(())
}

/// Corrupt and restore only test-owned objects. An interrupted write and an
/// interrupted deletion have different inventory and a live file must survive both.
#[tokio::test]
async fn resumable_cleanup_respects_ownership_after_restart() -> Result<()> {
    use nuages::prelude::*;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::fs;

    let dir = tempfile::tempdir()?;
    let project = super::build(FileStorage::local())
        .connections(1)
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let user = app.auth()?.create_user("editor", &password).await?;
    app.auth()?.set_staff(user.id, true).await?;
    let mut client = super::login(&app, "editor", &password).await?;
    let row = client
        .post_json("/api/entries/", json!({"title":"Desk","visible":true}))
        .await?
        .expect_status(201)
        .json()?;
    let path = format!("/api/entries/{}/files/", row["id"].as_str().unwrap());
    let posted = client
        .upload_files(&path, 1, &[("poster", "old.txt", b"old")])
        .await?
        .expect_status(200)
        .json()?;
    let old = posted["files"][0]["url"].as_str().unwrap();
    let root = dir.path().join(".local/files/objects");
    let previous = root.read_dir()?.next().unwrap()?.path();

    // Refuse a partial write without disturbing the old DB state. No
    // dependence on the effective user's Unix file permissions.
    let offline = dir.path().join("offline");
    fs::rename(&root, &offline)?;
    fs::write(&root, b"maintenance")?;
    client
        .upload_files(&path, 2, &[("poster", "lost.txt", b"missing")])
        .await?
        .expect_status(503);
    fs::remove_file(&root)?;
    fs::rename(&offline, &root)?;
    app.cleanup().await?;
    assert_eq!(client.get(&path).await?.json()?, posted);
    assert_eq!(client.get(old).await?.expect_status(200).bytes(), b"old");

    // Equal length is insufficient for both download and removal. The
    // successful replacement must still return its new version and files.
    fs::write(&previous, b"bad")?;
    client.get(old).await?.expect_status(503);
    let replacement = client
        .upload_files(
            &path,
            2,
            &[
                ("documents", "first.txt", b"form A"),
                ("documents", "second.txt", b"form B"),
                ("poster", "new.txt", b"new"),
            ],
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(replacement["version"], 3);
    assert_eq!(fs::read(&previous)?, b"bad");
    assert!(matches!(app.cleanup().await, Err(Error::Unavailable)));
    client.get(old).await?.expect_status(404);
    let live = replacement["files"][2]["url"].as_str().unwrap();
    app.close().await;
    drop(client);

    let options = SqliteConnectOptions::new().filename(project.database_path().unwrap());
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let keys: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT storage_key FROM nuages_attachment
        WHERE slot='documents' AND status='linked' ORDER BY position_in_slot",
    )
    .fetch_all(&db)
    .await?;
    assert_eq!(keys.len(), 2);
    for (key, status) in keys.iter().zip(["writing", "deleting"]) {
        fs::remove_file(root.join(hex::encode(key)))?;
        sqlx::query(
            "UPDATE nuages_attachment SET status=?,publishing=?,expires_at=0 WHERE storage_key=?",
        )
        .bind(status)
        .bind(status == "writing")
        .bind(key.as_slice())
        .execute(&db)
        .await?;
    }
    db.close().await;
    let scratch = root.join(format!(
        ".nuages-{}.part",
        hex::encode(Sha256::digest(&keys[0]))
    ));
    let mut interrupted = b"fo\0\0\0\0".to_vec();
    interrupted.extend_from_slice(&keys[0]);
    fs::write(&scratch, interrupted)?;
    let stray = root.join("unknown");
    fs::write(&stray, b"untracked")?;
    fs::write(&previous, b"old")?;

    let resumed = project.start().await?;
    let (one, two) = tokio::join!(resumed.cleanup(), resumed.cleanup());
    assert_eq!(one? + two?, 3);
    assert_eq!(resumed.cleanup().await?, 0);
    assert!(!previous.exists() && !scratch.exists());
    assert_eq!(fs::read(&stray)?, b"untracked");
    assert_eq!(
        resumed.client().get(live).await?.expect_status(200).bytes(),
        b"new"
    );
    resumed.close().await;
    Ok(())
}

#[tokio::test]
async fn empty_database_binds_one_store_and_a_complete_backup_can_relocate() -> Result<()> {
    use nuages::prelude::*;
    use serde_json::json;
    use std::fs;

    let db = tempfile::tempdir()?;
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let database = db.path().join("shared.sqlite3");
    let project = |root: &tempfile::TempDir, path: &std::path::Path| {
        super::build(FileStorage::local())
            .database_url(&format!("sqlite://{}", path.display()))
            .project(root.path())
    };
    let a = project(&first, &database)?;
    let b = project(&second, &database)?;
    a.migrations().make()?;
    b.migrations().make()?;
    a.migration_command("apply").await?;
    let (app, original, copy) = match tokio::join!(a.start(), b.start()) {
        (Ok(app), Err(Error::Schema(_))) => (app, first, second),
        (Err(Error::Schema(_)), Ok(app)) => (app, second, first),
        _ => panic!("only one storage root may open a new database"),
    };
    assert!(matches!(
        project(&copy, &database)?.start().await,
        Err(Error::Schema(_))
    ));
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = app.auth()?.create_user("owner", &password).await?;
    app.auth()?.set_staff(actor.id, true).await?;
    let mut client = super::login(&app, "owner", &password).await?;
    let row = client
        .post_json("/api/entries/", json!({"title":"City","visible":true}))
        .await?
        .expect_status(201)
        .json()?;
    let path = format!("/api/entries/{}/files/", row["id"].as_str().unwrap());
    let saved = client
        .upload_files(&path, 1, &[("poster", "event.txt", b"original")])
        .await?
        .expect_status(200)
        .json()?;
    let url = saved["files"][0]["url"].as_str().unwrap();
    drop(client);
    app.close().await;

    let restored = db.path().join("restored.sqlite3");
    let options = SqliteConnectOptions::new().filename(&database);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query("VACUUM INTO ?")
        .bind(restored.to_str().unwrap())
        .execute(&pool)
        .await?;
    pool.close().await;
    let source = original.path().join(".local/files");
    let target = copy.path().join(".local/files");
    for object in source.join("objects").read_dir()? {
        let object = object?;
        fs::copy(
            object.path(),
            target.join("objects").join(object.file_name()),
        )?;
    }
    let moved = project(&copy, &restored)?;
    assert!(matches!(moved.start().await, Err(Error::Schema(_))));
    fs::copy(source.join("store-id"), target.join("store-id"))?;
    let app = moved.start().await?;
    assert_eq!(
        app.client().get(url).await?.expect_status(200).bytes(),
        b"original"
    );
    app.close().await;
    Ok(())
}
