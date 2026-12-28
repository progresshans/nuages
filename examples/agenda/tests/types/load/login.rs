//! Check mixed writers, password recovery and overload on the same Agenda
//! database. No provider, user-supplied identifier or real mailbox is used.
use super::*;
use nuages::{
    Project,
    auth::{Auth, PasswordSnapshot},
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::path::Path;
use tokio::{sync::oneshot, task::spawn_blocking};

pub(super) fn activity(before: PasswordSnapshot, after: PasswordSnapshot) -> Value {
    json!({
        "workers":after.workers, "queue_capacity":after.queue_capacity,
        "max_wait_ms":after.max_wait.map(|delay| delay.as_millis()), "running":after.running,"queued":after.queued,
        "completed":after.completed-before.completed, "rejected":after.rejected-before.rejected,
        "timed_out":after.timed_out-before.timed_out, "cancelled":after.cancelled-before.cancelled,
        "wait_us":after.wait_us-before.wait_us, "compute_us":after.compute_us-before.compute_us
    })
}

// Inspect only fixed profile labels for the three synthetic accounts.
// The database never returns credential material to the measurement code.
async fn profiles(project: &Project, engine: &str) -> Result<Vec<String>> {
    const LABELS: &str = "SELECT CASE
        WHEN password_hash LIKE '$argon2id$v=19$m=7168,t=5,p=1$%' THEN 'compact'
        WHEN password_hash LIKE '$argon2id$v=19$m=19456,t=2,p=1$%' THEN 'legacy'
        WHEN password_hash LIKE '$pbkdf2-sha256$i=600000,l=32$%' THEN 'optional'
        ELSE 'unexpected' END
        FROM nuages_user WHERE username IN ('mixed_a','mixed_b','mixed_c') ORDER BY username";
    Ok(match engine {
        "sqlite" => {
            let path = project.database_path().ok_or(Error::Storage)?;
            let mut conn = SqliteConnection::connect_with(
                &SqliteConnectOptions::new().filename(path).read_only(true),
            )
            .await?;
            sqlx::query_scalar(LABELS).fetch_all(&mut conn).await?
        }
        #[cfg(feature = "postgres")]
        "pg" => {
            let mut conn = sqlx::PgConnection::connect(&isolated::database_url()?).await?;
            sqlx::query_scalar(LABELS).fetch_all(&mut conn).await?
        }
        #[cfg(feature = "mysql")]
        "mysql" => {
            let mut conn = sqlx::MySqlConnection::connect(&isolated::database_url()?).await?;
            sqlx::query_scalar(LABELS).fetch_all(&mut conn).await?
        }
        _ => return Err(Error::Invalid("missing workload database feature")),
    })
}

pub(super) async fn login(app: &Application, name: &str, password: &str) -> Result<Duration> {
    let mut guest = app.client();
    let previous = guest.csrf().await?;
    let credentials = json!({"username":name, "password":password});
    let start = Instant::now();
    let response = guest
        .post_json(LOGIN, credentials)
        .await?
        .expect_status(200);
    let elapsed = start.elapsed();
    let signed_in = response.json()?;
    assert!(signed_in["user"]["username"] == name);
    assert!(
        signed_in["csrf"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s != previous)
    );
    let session = guest
        .get("/api/session/")
        .await?
        .expect_status(200)
        .json()?;
    assert!(signed_in["user"] == session["user"]);
    Ok(elapsed)
}

async fn public_read(app: &Application, guide: &[Value]) -> Result<Duration> {
    let mut client = app.client();
    let start = Instant::now();
    let response = client.get(GUIDE).await?.expect_status(200);
    let elapsed = start.elapsed();
    check_guide(&response.json()?, guide)?;
    Ok(elapsed)
}

pub(super) async fn exercise(root: &Path, engine: &str, guide: &[Value]) -> Result<()> {
    use PasswordProfile::{Argon2id19MiB, Pbkdf2Sha256};
    let project = |accounts| definition(engine)?.accounts(accounts).project(root);
    let compat = project(
        Accounts::default()
            .password_profile(Argon2id19MiB)
            .local_mailbox()
            .reset_url("/recover"),
    )?;
    let previous = compat.start().await?;
    let a = UuidKey::<()>::new_v4()?.to_string();
    let id = previous.auth()?.create_user("mixed_a", &a).await?.id;
    previous
        .auth()?
        .provision_staff(id, "organizers", "agenda.manage")
        .await?;
    let auth = previous.auth()?;
    let staff = auth
        .login(&auth.session(None).await?, "mixed_a", &a)
        .await?;
    previous.close().await;

    let optional = project(Accounts::default().password_profile(Pbkdf2Sha256))?
        .start()
        .await?;
    let b = UuidKey::<()>::new_v4()?.to_string();
    let id = optional.auth()?.create_user("mixed_b", &b).await?.id;
    optional
        .auth()?
        .set_verified_email(id, "mixed-b@example.test")
        .await?;
    optional.close().await;

    let current = project(Accounts::default())?.start().await?;
    let c = UuidKey::<()>::new_v4()?.to_string();
    current.auth()?.create_user("mixed_c", &c).await?;
    login(&current, "mixed_a", &a).await?;
    let auth = current.auth()?;
    let old = auth
        .login(&auth.session(None).await?, "mixed_b", &b)
        .await?;
    current.close().await;
    let initial = profiles(&compat, engine).await?;
    assert_eq!(initial, ["legacy", "optional", "compact"]);

    let migrate = project(Accounts::default().rehash_from(Argon2id19MiB))?
        .start()
        .await?;
    let auth = migrate.auth()?;
    let before = auth.password_snapshot();
    let (legacy, optional, current, public) = tokio::try_join!(
        login(&migrate, "mixed_a", &a),
        login(&migrate, "mixed_b", &b),
        login(&migrate, "mixed_c", &c),
        public_read(&migrate, guide),
    )?;
    let after = auth.password_snapshot();
    assert_eq!(after.completed - before.completed, 3);
    let session = auth
        .existing_session(staff.token())
        .await?
        .ok_or(Error::Storage)?;
    assert!(
        session
            .actor()
            .is_some_and(|u| u.is_staff() && u.can("agenda.manage"))
    );
    migrate.close().await;
    let migrated = profiles(&compat, engine).await?;
    assert_eq!(migrated, ["compact", "optional", "compact"]);

    // Restore the reader-compatible writer, not a P66-only binary. Recovery
    // must invalidate earlier sessions and replace just the selected account.
    let rollback = compat.start().await?;
    let auth = rollback.auth()?;
    login(&rollback, "mixed_a", &a).await?;
    login(&rollback, "mixed_b", &b).await?;
    auth.request_reset("mixed_b").await?;
    let mail = auth.take_mail().ok_or(Error::Storage)?;
    let new = UuidKey::<()>::new_v4()?.to_string();
    auth.reset_password(&mail.token, &new, &new).await?;
    assert!(auth.existing_session(old.token()).await?.is_none());
    assert!(auth.existing_session(staff.token()).await?.is_some());
    assert!(matches!(
        auth.reset_password(&mail.token, &new, &new).await,
        Err(Error::Validation(_))
    ));
    login(&rollback, "mixed_b", &new).await?;
    rollback.close().await;
    let recovered = profiles(&compat, engine).await?;
    assert_eq!(recovered, ["compact", "legacy", "compact"]);
    println!(
        "agenda_load {}",
        json!({
            "engine":engine,"pool":POOL,"operation":"transition",
            "initial":initial, "migrated":migrated, "recovered":recovered,
            "login_us":[legacy.as_micros(),optional.as_micros(),current.as_micros()],
            "guide_us":public.as_micros(), "password":activity(before,after)
        })
    );

    let pressure = project(
        Accounts::default()
            .login_failure_limit(1, 300)
            .password_capacity(1, 0)
            .password_max_wait(Duration::from_secs(60)),
    )?
    .start()
    .await?;
    saturation(&pressure, engine, guide, &a).await?;
    pressure.close().await;
    Ok(())
}

// Park a synthetic account creation in a private runtime's blocking queue.
// Hashing precedes DB acquisition. Cancel before dispatch, so no account is
// actually created. This occupies a real shared slot without a timing race or
// starving the application runtime's own DB and filesystem workers.
fn park(auth: Auth) -> (oneshot::Sender<()>, tokio::task::JoinHandle<Result<()>>) {
    let (release, resume) = oneshot::channel();
    let parked = spawn_blocking(move || {
        tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_time()
            .build()?
            .block_on(async {
                let (ready, started) = oneshot::channel();
                let (unblock, block) = oneshot::channel::<()>();
                let worker = spawn_blocking(move || {
                    let _ = ready.send(());
                    let _ = block.blocking_recv();
                });
                started.await.map_err(|_| Error::Internal)?;
                let pending = tokio::spawn(async move {
                    let temporary = UuidKey::<()>::new_v4()?.to_string();
                    auth.create_user("parked", &temporary).await
                });
                let _ = resume.await;
                pending.abort();
                assert!(matches!(pending.await, Err(e) if e.is_cancelled()));
                let _ = unblock.send(());
                worker.await.map_err(|_| Error::Internal)?;
                Ok(())
            })
    });
    (release, parked)
}

async fn saturation(
    app: &Application,
    engine: &str,
    guide: &[Value],
    password: &str,
) -> Result<()> {
    let auth = app.auth()?;
    let denied = json!({"username":"mixed_c","password":"incorrect"});
    app.client()
        .post_json(LOGIN, denied.clone())
        .await?
        .expect_status(422);
    let before = auth.password_snapshot();
    let (release, parked) = park(auth.clone());
    tokio::time::timeout(Duration::from_secs(10), async {
        while auth.password_snapshot().queued == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(|_| Error::Timeout)?;

    const READS: usize = 2;
    let gate = Arc::new(Barrier::new(PEAK + READS));
    let mut wave = JoinSet::new();
    let prior = app.metrics().database_snapshot();
    for index in 0..PEAK + READS {
        let mut client = app.client();
        let request = match index {
            0 => Some(denied.clone()),
            i if i < PEAK => Some(json!({"username":"mixed_a","password":password})),
            _ => None,
        };
        if request.is_some() {
            client.csrf().await?;
        }
        let start = gate.clone();
        wave.spawn(async move {
            start.wait().await;
            let now = Instant::now();
            let response = match request {
                Some(body) => client.post_json(LOGIN, body).await?,
                None => client.get(GUIDE).await?,
            };
            Ok::<_, Error>(Observation {
                index,
                elapsed: now.elapsed(),
                response,
            })
        });
    }
    let mut samples = Vec::new();
    while let Some(result) = wave.join_next().await {
        let sample = result.map_err(|_| Error::Internal)??;
        let response = &sample.response;
        match sample.index {
            0 => {
                assert_eq!(response.status(), 429);
                assert_eq!(response.json()?["code"], "rate_limited");
                assert!(
                    response
                        .header("retry-after")
                        .and_then(|s| s.parse::<u64>().ok())
                        .is_some_and(|s| (1..=300).contains(&s))
                );
            }
            i if i < PEAK => {
                assert_eq!(response.status(), 503);
                assert_eq!(response.json()?["code"], "unavailable");
            }
            _ => {
                assert_eq!(response.status(), 200);
                check_guide(&response.json()?, guide)?;
            }
        }
        samples.push(sample);
    }
    let stalled = auth.password_snapshot();
    assert_eq!(stalled.queued, 1);
    assert_eq!(stalled.completed, before.completed);
    assert_eq!(stalled.rejected - before.rejected, (PEAK - 1) as u64);
    assert_eq!(samples.len(), PEAK + READS);
    let _ = release.send(());
    parked.await.map_err(|_| Error::Internal)??;
    let recovery = login(app, "mixed_a", password).await?;
    let after = auth.password_snapshot();
    let pool = app.metrics().database_snapshot();
    assert_eq!(
        (pool.failures, pool.cancelled),
        (prior.failures, prior.cancelled)
    );
    assert_eq!(after.cancelled - before.cancelled, 1);
    assert_eq!(after.completed - before.completed, 1);
    assert_eq!(after.timed_out, before.timed_out);
    assert_eq!((after.running, after.queued), (0, 0));
    assert!(matches!(
        auth.find_user("parked").await,
        Err(Error::NotFound)
    ));
    let count = |status| {
        samples
            .iter()
            .filter(|s| s.response.status() == status)
            .count()
    };
    let timing = |status| latency(samples.iter().filter(|s| s.response.status() == status));
    println!(
        "agenda_load {}",
        json!({
            "engine":engine,"pool":POOL,"operation":"overload","concurrency":PEAK,
            "throttled":count(429),"unavailable":count(503),"guides":count(200),"queued":stalled.queued,
            "rejection_latency_us":timing(503),"guide_latency_us":timing(200),"retry_us":recovery.as_micros(),
            "password":activity(before,after)
        })
    );
    Ok(())
}

#[tokio::test]
async fn on_local_sqlite() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = definition("sqlite")?.project(root.path())?;
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    exercise(root.path(), "sqlite", &[]).await
}
