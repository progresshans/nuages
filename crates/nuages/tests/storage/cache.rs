//! Verify cache hits and misses using the real session and transaction APIs.
use nuages::{Client, prelude::*};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

mod writes;

const GROUP: &str = "reports.daily";
const REPORT: &str = "/reports/";

#[derive(Default)]
struct Counters {
    loads: AtomicUsize,
    access: AtomicBool,
}

// A mixed-case reserved word requires the same quoting as auth and migrations.
struct Reader;
impl Entity for Reader {
    const TABLE: &'static str = "Order";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
}

fn definition(cache: Cache, counts: Arc<Counters>) -> App {
    let report = Route::get(
        "reports",
        REPORT,
        || json!({"type":"integer"}),
        move |ctx: Context| {
            let counts = counts.clone();
            async move {
                let mut cmd = ctx.snapshot().await?;
                let mut key = CacheKey::new(GROUP, 1).vary("total")?;
                if ctx.query::<bool>("private")? != Some(true) {
                    key = key.shared(Duration::from_secs(60))?;
                }
                let load = async |_: &mut Command| -> Result<usize> {
                    Ok(counts.loads.fetch_add(1, Ordering::SeqCst) + 1)
                };
                let allowed = |_: &Actor| counts.access.load(Ordering::SeqCst);
                let first = cmd.cached(&key, allowed, load).await?;
                // A request-local hit still must run the access decision.
                let second: usize = cmd
                    .cached(&key, allowed, async |_| Err(Error::Internal))
                    .await?;
                assert_eq!(first, second);
                assert!(matches!(
                    cmd.cached::<usize>(&key, |_| false, async |_| Err(Error::Internal))
                        .await,
                    Err(Error::Forbidden)
                ));
                cmd.commit().await?;
                ctx.json(first)
            }
        },
    )
    .query(QueryParam::boolean("private"));
    App::new("Cache")
        .api_only()
        .commands()
        .accounts(Accounts::username().user_model::<Reader>())
        .cache(cache)
        .route(report)
}

async fn sign_in(app: &Application, user: &str, password: &str) -> Result<Client> {
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":user,"password":password}),
    )
    .await?
    .expect_status(200);
    Ok(c)
}

async fn exercise(database: Option<&str>, cache: Cache) -> Result<()> {
    let root = tempfile::tempdir()?;
    let counters = Arc::new(Counters::default());
    counters.access.store(true, Ordering::SeqCst);
    let loads = Arc::new(AtomicUsize::new(0));
    let site = writes::register(definition(cache, counters.clone()), loads.clone());
    let site = if let Some(url) = database {
        site.database_url(url)
    } else {
        site
    };
    let project = site.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let auth = app.auth()?;
    let user = auth.create_user("First", &password).await?;
    let principal = user.key_for::<Reader>().unwrap();
    auth.create_user("Second", &password).await?;
    let mut one = sign_in(&app, "First", &password).await?;
    let mut two = sign_in(&app, "Second", &password).await?;
    let first = one.get(REPORT).await?.expect_status(200).json()?;
    assert_eq!(one.get(REPORT).await?.json()?, first);
    assert_ne!(two.get(REPORT).await?.json()?, first);
    assert_ne!(one.get("/reports/?lang=en").await?.json()?, first);
    let private = "/reports/?private=true";
    assert_ne!(
        one.get(private).await?.json()?,
        one.get(private).await?.json()?
    );
    counters.access.store(false, Ordering::SeqCst);
    one.get(REPORT).await?.expect_status(403);
    counters.access.store(true, Ordering::SeqCst);
    let mut edit = app.command(principal).await?;
    edit.invalidate_cache(GROUP).await?;
    edit.rollback().await?;
    assert_eq!(one.get(REPORT).await?.json()?, first);
    let mut edit = app.command(principal).await?;
    let rolled: Result<()> = edit
        .savepoint(async |inner| {
            inner.invalidate_cache(GROUP).await?;
            Err(Error::Forbidden)
        })
        .await;
    assert!(rolled.is_err());
    edit.commit().await?;
    assert_eq!(one.get(REPORT).await?.json()?, first);
    let mut edit = app.command(principal).await?;
    assert!(matches!(
        edit.cached(&CacheKey::new(GROUP, 1), |_| true, async |_| Ok(42))
            .await,
        Err(Error::Forbidden)
    ));
    edit.invalidate_cache(GROUP).await?;
    edit.commit().await?;
    let updated = one.get(REPORT).await?.expect_status(200).json()?;
    assert_ne!(updated, first);
    auth.set_staff(user.id, true).await?;
    one.get(REPORT).await?.expect_status(401);
    let mut fresh = sign_in(&app, "First", &password).await?;
    assert_ne!(fresh.get(REPORT).await?.json()?, updated);
    writes::exercise(&app, principal, &mut fresh, &mut two, loads).await?;
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn session_language_and_commit_boundaries() -> Result<()> {
    exercise(None, Cache::memory("reports", 64)?).await
}

#[tokio::test]
#[ignore = "requires an isolated DB via ./db verify --cache"]
async fn isolated_reports() -> Result<()> {
    exercise(
        Some(&super::isolated::database_url()?),
        Cache::memory("reports", 64)?,
    )
    .await
}

#[cfg(all(feature = "redis", feature = "sqlite"))]
#[tokio::test]
#[ignore = "requires an isolated loopback Redis-compatible service"]
async fn isolated_redis() -> Result<()> {
    let url =
        std::env::var("NUAGES_TEST_REDIS_URL").map_err(|_| Error::Invalid("Redis test URL"))?;
    if !url.starts_with("redis://127.0.0.1:") {
        return Err(Error::Invalid("loopback Redis required"));
    }
    let ns = UuidKey::<()>::new_v4()?.to_string();
    exercise(None, Cache::redis(&ns, &url, Duration::from_secs(2))?).await
}

#[cfg(all(feature = "redis", feature = "sqlite"))]
#[tokio::test]
async fn unavailable_cache_still_enforces_access() -> Result<()> {
    let root = tempfile::tempdir()?;
    let offline = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("redis://{}/", offline.local_addr()?);
    let counts = Arc::new(Counters::default());
    let app = definition(
        Cache::redis("test", &url, Duration::from_millis(40))?,
        counts.clone(),
    );
    let project = app.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("First", &password).await?;
    let mut c = sign_in(&app, "First", &password).await?;
    c.get(REPORT).await?.expect_status(403);
    assert_eq!(counts.loads.load(Ordering::SeqCst), 0);
    counts.access.store(true, Ordering::SeqCst);
    c.get(REPORT).await?.expect_status(200);
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
mod scoped {
    use super::*;

    #[derive(Model)]
    #[model(name = "cache.Office", table = "cache_office")]
    struct Office {
        id: Key<Self>,
        label: String,
    }
    #[derive(Model)]
    #[model(name="cache.Grant",table="cache_grant",scope=office,unique(office,account))]
    struct Grant {
        id: Key<Self>,
        #[column(on_delete=Restrict)]
        office: Ref<Office>,
        #[column(on_delete=Restrict)]
        account: Ref<User>,
        active: bool,
        manager: bool,
    }
    #[tokio::test]
    async fn membership_fields_and_revocation_are_checked_before_hits() -> Result<()> {
        let root = tempfile::tempdir()?;
        let report = Route::get(
            "office",
            "/office/{id}/",
            || json!({"type":"boolean"}),
            |ctx: Context| async move {
                let mut read = ctx.snapshot().await?;
                let org = ctx.path_key::<Office>("id")?;
                let grant = read.membership(org, Grant::ACCOUNT, Grant::ACTIVE).await?;
                let key = CacheKey::new("report", 1).shared(Duration::from_secs(60))?;
                let allowed = grant.manager;
                let flag = read
                    .cached(&key, |_| true, async move |_| Ok(allowed))
                    .await?;
                read.commit().await?;
                ctx.json(flag)
            },
        );
        let project = App::new("Offices")
            .accounts(Accounts::username())
            .api_only()
            .commands()
            .cache(Cache::memory("tenant", 16)?)
            .model::<Office>()
            .model::<Grant>()
            .route(report)
            .project(root.path())?;
        project.migrations().make()?;
        project.migration_command("apply").await?;
        let app = project.start().await?;
        let pass = UuidKey::<()>::new_v4()?.to_string();
        let actor = app.auth()?.create_user("Reader", &pass).await?;
        let id = actor.key_for::<User>().unwrap();
        let mut tx = app.transaction().await?;
        let office = tx
            .insert(vec![Office::LABEL.set("Garden".into())])
            .await?
            .id;
        tx.scope(office)?;
        let grant = tx
            .insert(vec![
                Grant::ACCOUNT.set(Ref::new(id)),
                Grant::ACTIVE.set(true),
                Grant::MANAGER.set(true),
            ])
            .await?;
        tx.commit().await?;
        let url = format!("/office/{office}/");
        let mut browser = sign_in(&app, "Reader", &pass).await?;
        assert_eq!(browser.get(&url).await?.expect_status(200).json()?, true);
        for (field, active) in [(Grant::MANAGER, true), (Grant::ACTIVE, false)] {
            let mut tx = app.transaction().await?;
            tx.scope(office)?;
            tx.update(
                &QuerySet::new(Grant::ACCOUNT.belongs_to(id)),
                grant.id,
                None,
                vec![field.set(false)],
            )
            .await?;
            tx.commit().await?;
            let reply = browser.get(&url).await?;
            if active {
                assert_eq!(reply.expect_status(200).json()?, false);
            } else {
                reply.expect_status(404);
            }
        }
        app.close().await;
        Ok(())
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn cancellation_stops_a_waiting_loader_and_writes_cannot_alias_read_results() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = App::new("Reports")
        .commands()
        .api_only()
        .accounts(Accounts::username())
        .route(Route::post(
            "write_report",
            REPORT,
            || json!({"type":"object"}),
            || json!({"type":"integer"}),
            |ctx| async move {
                let mut cmd = ctx.snapshot().await?;
                let value = cmd
                    .cached(&CacheKey::new(GROUP, 1), |_| true, async |_| Ok(44))
                    .await?;
                ctx.json(value)
            },
        ))
        .route(Route::get(
            "report",
            REPORT,
            || json!({"type":"integer"}),
            |ctx| async move {
                let limit = Deadline::cancellable();
                let mut cmd = ctx.snapshot_with(&limit).await?;
                let interrupted = cmd
                    .cached::<i64>(
                        &CacheKey::new(GROUP, 1),
                        |_| true,
                        async move |_| {
                            limit.cancel();
                            std::future::pending().await
                        },
                    )
                    .await;
                assert!(matches!(interrupted, Err(Error::Cancelled)));
                assert!(matches!(cmd.commit().await, Err(Error::Cancelled)));
                ctx.json(42)
            },
        ))
        .project(root.path())?;
    site.migrations().make()?;
    site.migration_command("apply").await?;
    let app = site.start().await?;
    let pass = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("Reader", &pass).await?;
    let mut client = sign_in(&app, "Reader", &pass).await?;
    client
        .post_json(REPORT, json!({}))
        .await?
        .expect_status(403);
    tokio::time::timeout(Duration::from_secs(3), client.get(REPORT))
        .await
        .map_err(|_| Error::Timeout)??
        .expect_status(200);
    app.close().await;
    Ok(())
}
