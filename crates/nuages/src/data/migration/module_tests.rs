use super::Migrations;
use crate::{
    Error, Result,
    db::{self, Dialect, Pool},
    tasks,
};
use std::{fs, path::Path};

fn legacy(path: &Path) -> Migrations {
    Migrations::new(path).module("tasks", tasks::SCHEMA)
}

#[test]
fn task_storage_identifies_its_version_and_only_upgrades_the_known_schema() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let old = legacy(dir.path());
    let original = fs::read(old.make()?.unwrap())?;
    let current = Migrations::new(dir.path()).task_queue();
    assert!(
        matches!(current.check_history(), Err(Error::Schema(s)) if s.contains("tasks v1 to v2"))
    );
    let path = current.make()?.unwrap();
    let file: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(file["before"]["modules"]["tasks"], tasks::SCHEMA.trim());
    assert_eq!(
        file["after"]["modules"]["tasks"],
        serde_json::json!({"version":2})
    );
    assert_eq!(
        file["operations"],
        serde_json::json!([{"op":"upgrade_module","name":"tasks","from":1,"to":2}])
    );
    let history = current.ready()?;
    let fresh_dir = tempfile::tempdir()?;
    let fresh = Migrations::new(fresh_dir.path()).task_queue();
    fresh.make()?;
    assert!(history.latest == fresh.ready()?.latest);
    assert!(old.make().is_err());
    for key in ["version", "extra"] {
        let mut edited = file.clone();
        edited["after"]["modules"]["tasks"][key] = serde_json::json!(9);
        fs::write(&path, serde_json::to_vec(&edited)?)?;
        assert!(current.check_history().is_err());
    }
    let mut edited = file;
    edited["operations"][0]["from"] = serde_json::json!(0);
    fs::write(&path, serde_json::to_vec(&edited)?)?;
    assert!(current.check_history().is_err());
    assert_eq!(fs::read(dir.path().join("000001.json"))?, original);

    let foreign = tempfile::tempdir()?;
    let other = Migrations::new(foreign.path())
        .module("tasks", "CREATE TABLE custom_task (id INTEGER PRIMARY KEY)");
    other.make()?;
    assert!(Migrations::new(foreign.path()).task_queue().make().is_err());
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn interrupted_task_upgrade_keeps_the_old_history_and_resumes() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 2, db::Open::Apply)
        .await?;
    exercise(&pool, &root.path().join("migrations")).await?;
    pool.close().await;
    Ok(())
}

pub(super) async fn exercise(pool: &Pool, path: &Path) -> Result<()> {
    let first = legacy(path);
    let original = first.make()?.unwrap();
    let bytes = fs::read(&original)?;
    // A previous binary must use its own original history directory.
    let previous = tempfile::tempdir()?;
    fs::write(previous.path().join("000001.json"), &bytes)?;
    let previous_release = legacy(previous.path());
    pool.migrate(&first, "apply").await?;
    let id = "00000000-0000-4000-a000-000000000001";
    let payload = r#"{"task":"예약","attempt":3}"#;
    let snapshot = async || -> Result<(String, String)> {
        let mut c = pool.acquire().await?;
        Ok(db::query_as::<(String, String)>(
            "SELECT t.payload,h.reason FROM nuages_task t
             JOIN nuages_task_history h ON t.id=h.task_id AND t.generation=h.generation
             WHERE t.id=? AND t.status='unknown' AND t.attempts=3 AND t.generation=4
               AND t.created_at=7 AND t.ready_at=9 AND h.status=t.status AND t.event_key=?",
        )
        .bind(id)
        .bind([7u8; 32].as_slice())
        .fetch_one(&mut c)
        .await?)
    };
    {
        let mut c = pool.acquire().await?;
        db::query(
            "INSERT INTO nuages_task(id,event_key,route,payload,status,attempts,generation,ready_at,created_at)
             VALUES(?,?,'delivery',?,'unknown',3,4,9,7)",
        )
             .bind(id).bind([7u8;32].as_slice()).bind(payload).execute(&mut c).await?;
        db::query(
            "INSERT INTO nuages_task_history(task_id,generation,status,reason,changed_at)
             VALUES(?,4,'unknown','interrupted',8)",
        )
        .bind(id)
        .execute(&mut c)
        .await?;
    }
    let before = snapshot().await?;
    let current = Migrations::new(path).task_queue();
    let added = current.make()?.unwrap();
    let recorded = fs::read(&added)?;
    let plan = pool.migrate(&current, "plan").await?;
    assert!(plan.contains("nuages_task_created") && plan.contains("nuages_task_status_created"));
    assert!(!plan.contains("CREATE TABLE nuages_task"));
    match pool {
        #[cfg(feature = "sqlite")]
        Pool::Sqlite(p, _) => {
            // Reject COMMIT after the real DDL and history writes. Discard
            // this connection and open a fresh one to inspect the rollback.
            use std::sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            };
            let reached = Arc::new(AtomicBool::new(false));
            let seen = reached.clone();
            let mut c = p.acquire().await?;
            c.close_on_drop();
            c.lock_handle().await?.set_commit_hook(move || {
                seen.store(true, Ordering::SeqCst);
                false
            });
            assert!(current.apply(&mut c).await.is_err());
            assert!(reached.load(Ordering::SeqCst));
        }
        #[cfg(any(feature = "postgres", feature = "mysql"))]
        _ => super::server::tests::interrupt_module(pool, &current).await?,
    }
    assert_eq!(snapshot().await?, before);
    assert!(pool.migrate(&current, "check").await.is_err());
    let status = pool.migrate(&current, "status").await?;
    let retry = pool.migrate(&current, "plan").await?;
    if pool.dialect() == Dialect::MySql {
        assert!(status.contains("recorded=0, observed=1/2"));
        assert!(!retry.contains("nuages_task_created"));
        assert!(retry.contains("nuages_task_status_created"));
    } else {
        assert!(status.contains("pending"));
        assert_eq!(retry, plan);
        pool.migrate(&previous_release, "check").await?;
    }
    assert!(
        pool.migrate(&current, "apply")
            .await?
            .contains("1 migration")
    );
    pool.migrate(&current, "check").await?;
    assert!(pool.migrate(&previous_release, "check").await.is_err());
    assert!(
        pool.migrate(&current, "apply")
            .await?
            .contains("0 migration")
    );
    assert_eq!(snapshot().await?, before);
    assert!(current.make()?.is_none());
    assert_eq!(fs::read(original)?, bytes);
    assert_eq!(fs::read(added)?, recorded);
    Ok(())
}
