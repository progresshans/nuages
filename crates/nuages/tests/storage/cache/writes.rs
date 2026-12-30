//! Two branches use the same report. A resource and a storage-only model
//! contribute to its total. Neither registration grants raw model access.
use super::{REPORT, Reader};
use nuages::{Client, prelude::*};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const TOTAL: &str = "reports.available";

#[derive(Model)]
#[model(name = "cache.Branch", table = "cache_branch")]
struct Branch {
    id: Key<Self>,
    name: String,
}

#[derive(Model)]
#[model(name="cache.Access", table="cache_access", scope=branch, unique(branch,reader))]
struct Access {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    branch: Ref<Branch>,
    #[column(on_delete=Restrict)]
    reader: Ref<Reader>,
    active: bool,
}

#[derive(Model)]
#[model(name="cache.Stock", table="cache_stock", scope=branch)]
struct Stock {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    branch: Ref<Branch>,
    available: bool,
}

#[derive(Model)]
#[model(name="cache.Notice", table="cache_notice", scope=branch)]
#[schema(fields(id, visible, version))]
struct Notice {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    branch: Ref<Branch>,
    visible: bool,
    version: Revision,
}

impl Policy for Notice {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn allows(&self, _: &Actor, _: Action) -> bool {
        true
    }
}

pub(super) fn register(app: App, loads: Arc<AtomicUsize>) -> App {
    app.invalidate_cache_on::<Stock>(TOTAL)
        .invalidate_cache_on::<Notice>(TOTAL)
        .model::<Stock>()
        .mount(
            Resource::<Notice>::new()
                .name("reports.notices")
                .api("/branches/{org}/notices/")
                .membership(Notice::BRANCH, Access::READER, Access::ACTIVE, |_| {
                    Some("reader")
                }),
        )
        .route(Route::get(
            "available",
            "/branches/{org}/",
            || json!({"type":"integer"}),
            move |ctx: Context| {
                let loads = loads.clone();
                async move {
                    let id = ctx.path_key::<Branch>("org")?;
                    let mut read = ctx.snapshot().await?;
                    read.membership(id, Access::READER, Access::ACTIVE).await?;
                    let key = CacheKey::new(TOTAL, 1).shared(Duration::from_secs(300))?;
                    let count = read
                        .cached(
                            &key,
                            |_| true,
                            async move |snapshot| {
                                loads.fetch_add(1, Ordering::SeqCst);
                                let stock = snapshot
                                    .count(&QuerySet::new(Stock::AVAILABLE.eq(true)))
                                    .await?;
                                let notices = snapshot
                                    .resource::<Notice>("reports.notices")?
                                    .filter_expr(Notice::VISIBLE.eq(true))
                                    .count()
                                    .await?;
                                Ok(stock + notices)
                            },
                        )
                        .await?;
                    read.commit().await?;
                    ctx.json(count)
                }
            },
        ))
}

async fn branch(app: &Application, user: Key<Reader>, name: &str) -> Result<Key<Branch>> {
    let mut tx = app.transaction().await?;
    let id = tx.insert(vec![Branch::NAME.set(name.into())]).await?.id;
    tx.scope(id)?;
    tx.insert(vec![
        Access::READER.set(Ref::new(user)),
        Access::ACTIVE.set(true),
    ])
    .await?;
    tx.commit().await?;
    Ok(id)
}

pub(super) async fn exercise(
    app: &Application,
    user: Key<Reader>,
    client: &mut Client,
    outsider: &mut Client,
    loads: Arc<AtomicUsize>,
) -> Result<()> {
    let a = branch(app, user, "East").await?;
    let b = branch(app, user, "West").await?;
    let east = format!("/branches/{a}/");
    let west = format!("/branches/{b}/");
    let other_group = client.get(REPORT).await?.json()?;
    let total = async |client: &mut Client, path: &str, expected: i64| -> Result<()> {
        assert_eq!(client.get(path).await?.expect_status(200).json()?, expected);
        Ok(())
    };
    total(client, &east, 0).await?;
    total(client, &west, 0).await?;
    outsider.get(&east).await?.expect_status(404);

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    assert!(matches!(
        tx.insert(vec![Notice::VISIBLE.set(true)]).await,
        Err(Error::Forbidden)
    ));
    tx.insert(vec![Stock::AVAILABLE.set(true)]).await?;
    tx.rollback().await?;
    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    let discarded: Result<()> = tx
        .savepoint(async |inner| {
            inner.insert(vec![Stock::AVAILABLE.set(true)]).await?;
            Err(Error::Duplicate)
        })
        .await;
    assert!(matches!(discarded, Err(Error::Duplicate)));
    let empty = QuerySet::<Stock>::new(Filter::none());
    assert_eq!(
        tx.update_where(&empty, vec![Stock::AVAILABLE.set(true)])
            .await?,
        0
    );
    tx.commit().await?;
    total(client, &east, 0).await?;
    assert_eq!(loads.load(Ordering::SeqCst), 2);

    let all = QuerySet::<Stock>::new(Filter::all());
    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    let row = tx.insert(vec![Stock::AVAILABLE.set(true)]).await?;
    let discarded: Result<()> = tx
        .savepoint(async |inner| {
            inner.delete(&all, row.id, None).await?;
            Err(Error::Forbidden)
        })
        .await;
    assert!(discarded.is_err());
    tx.commit().await?;
    total(client, &east, 1).await?;
    total(client, &west, 0).await?;
    assert_eq!(loads.load(Ordering::SeqCst), 3);

    let mut cmd = app.command(user).await?;
    cmd.membership(a, Access::READER, Access::ACTIVE).await?;
    cmd.update(&all, row.id, None, vec![Stock::AVAILABLE.set(false)])
        .await?;
    cmd.commit().await?;
    total(client, &east, 0).await?;

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    tx.insert_many(vec![
        vec![Stock::AVAILABLE.set(true)],
        vec![Stock::AVAILABLE.set(true)],
    ])
    .await?;
    tx.commit().await?;
    total(client, &east, 2).await?;

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    tx.set_many(&all, Stock::AVAILABLE, vec![(row.id, true)])
        .await?;
    tx.commit().await?;
    total(client, &east, 3).await?;

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    tx.delete(&all, row.id, None).await?;
    tx.commit().await?;
    total(client, &east, 2).await?;

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    tx.update_where(&all, vec![Stock::AVAILABLE.set(false)])
        .await?;
    tx.commit().await?;
    total(client, &east, 0).await?;

    let notices = format!("{east}notices/");
    let post = client
        .post_json(&notices, json!({"visible":true}))
        .await?
        .expect_status(201)
        .json()?;
    total(client, &east, 1).await?;
    let url = format!("{notices}{}/", post["id"].as_str().unwrap());
    client
        .patch_json(&url, json!({"visible":false,"version":1}))
        .await?
        .expect_status(200);
    total(client, &east, 0).await?;
    client
        .delete(&format!("{url}?version=2"))
        .await?
        .expect_status(204);
    total(client, &east, 0).await?;
    total(client, &west, 0).await?;
    assert_eq!(loads.load(Ordering::SeqCst), 11);
    assert_eq!(client.get(REPORT).await?.json()?, other_group);

    let mut cmd = app.command(user).await?;
    cmd.invalidate_cache(TOTAL).await?;
    cmd.commit().await?;
    total(client, &east, 0).await?;
    total(client, &west, 0).await?;
    assert_eq!(loads.load(Ordering::SeqCst), 13);

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    let keys = tx.keys(&all).await?;
    let changes = keys
        .iter()
        .map(|id| (*id, None, vec![Stock::AVAILABLE.set(true)]))
        .collect();
    assert_eq!(tx.update_many(&all, changes).await?, 2);
    tx.commit().await?;
    total(client, &east, 2).await?;
    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    tx.delete_many(&all, &[(keys[0], None)]).await?;
    tx.commit().await?;
    total(client, &east, 1).await?;
    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    tx.delete_where(&all).await?;
    tx.commit().await?;
    total(client, &east, 0).await?;
    total(client, &west, 0).await?;
    assert_eq!(loads.load(Ordering::SeqCst), 16);
    Ok(())
}

#[test]
fn registration_does_not_create_a_missing_model_or_enable_a_backend() -> Result<()> {
    let root = tempfile::tempdir()?;
    let base = || {
        App::new("Missing")
            .api_only()
            .invalidate_cache_on::<Branch>(TOTAL)
    };
    assert!(
        base()
            .cache(Cache::memory("test", 1)?)
            .project(root.path())
            .is_err()
    );
    assert!(base().model::<Branch>().project(root.path()).is_err());
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn generation_failure_aborts_the_business_write() -> Result<()> {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let root = tempfile::tempdir()?;
    let project = App::new("Failure")
        .api_only()
        .model::<Branch>()
        .cache(Cache::memory("test", 2)?)
        .invalidate_cache_on::<Branch>(TOTAL)
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(project.database_path().unwrap()),
    )
    .await?;
    for sql in [
        "CREATE TRIGGER blocked BEFORE INSERT ON nuages_cache_generation
         BEGIN SELECT RAISE(ABORT, 'generation unavailable'); END;",
        // A discarded write reports success but leaves the generation untouched.
        "CREATE TRIGGER blocked BEFORE INSERT ON nuages_cache_generation
         BEGIN SELECT RAISE(IGNORE); END;",
    ] {
        sqlx::raw_sql(sql).execute(&mut db).await?;
        let mut tx = app.transaction().await?;
        tx.insert(vec![Branch::NAME.set("rolled back".into())])
            .await?;
        assert!(tx.commit().await.is_err());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM cache_branch")
                .fetch_one(&mut db)
                .await?,
            0
        );
        sqlx::raw_sql("DROP TRIGGER blocked")
            .execute(&mut db)
            .await?;
    }

    // Force a statement error that leaves a changed row. Even if a caller
    // catches that error and commits, the old shared result must expire.
    let mut tx = app.transaction().await?;
    tx.insert(vec![Branch::NAME.set("earlier".into())]).await?;
    tx.commit().await?;
    sqlx::raw_sql(
        "CREATE TRIGGER partial AFTER UPDATE ON cache_branch
         BEGIN SELECT RAISE(FAIL, 'interrupted after write'); END;",
    )
    .execute(&mut db)
    .await?;
    let mut tx = app.transaction().await?;
    let result = tx
        .update_where(
            &QuerySet::new(Filter::all()),
            vec![Branch::NAME.set("later".into())],
        )
        .await;
    assert!(result.is_err());
    tx.commit().await?;
    let state: (String, i64) = sqlx::query_as(
        "SELECT name,generation FROM cache_branch CROSS JOIN nuages_cache_generation",
    )
    .fetch_one(&mut db)
    .await?;
    assert_eq!(state, ("later".into(), 2));
    db.close().await?;
    app.close().await;
    Ok(())
}
