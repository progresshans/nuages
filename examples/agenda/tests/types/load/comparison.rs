//! Opt-in, paired release measurements on the actual Agenda router.
//! Every account is local to this disposable database. Do not log inputs,
//! response bodies, passwords, cookies, or other account data.
use super::*;
use nuages::TestApp;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::io::Write as _;

const WARM: usize = 16;
const DEFAULT_WIDTHS: &[usize] = &[12, 100];
const PAIRED_WIDTHS: &[usize] = &[100, 500, 1000];

struct Plan {
    name: &'static str,
    app: App,
    prefix: &'static str,
    widths: Vec<usize>,
    mixed: bool,
}

// Explicit experiment inputs are read only for the capacity profile. Never
// let an exported tuning option silently change a default measurement.
fn capacity() -> Result<Accounts> {
    fn number(key: &'static str) -> Result<u16> {
        env::var(key)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(Error::Invalid(key))
    }
    let workers = number("NUAGES_LOGIN_WORKERS")?;
    let queued = number("NUAGES_LOGIN_QUEUE")?;
    let seconds = number("NUAGES_LOGIN_WAIT_SECONDS")?;
    Ok(agenda::accounts()
        .password_capacity(workers, queued)
        .password_max_wait(Duration::from_secs(seconds.into())))
}

impl Plan {
    fn select() -> Result<Self> {
        use PasswordProfile::{Argon2id7MiB, Argon2id19MiB, Pbkdf2Sha256};
        if let Ok(engine) = env::var("NUAGES_TEST_ENGINE")
            && engine != "sqlite"
        {
            return Err(Error::Invalid("the isolated login comparison uses SQLite"));
        }
        let (name, profile) = match env::var("NUAGES_LOGIN_PROFILE").as_deref() {
            Ok("default") => ("default", None),
            Ok("capacity") => ("capacity", None),
            Ok("reads_only") => ("reads_only", None),
            Ok("no_reserve") => ("no_reserve", None),
            Ok("argon7") => ("argon7", Some(Argon2id7MiB)),
            Ok("argon19") => ("argon19", Some(Argon2id19MiB)),
            Ok("pbkdf2") => ("pbkdf2", Some(Pbkdf2Sha256)),
            _ => {
                return Err(Error::Invalid(
                    "select NUAGES_LOGIN_PROFILE=default, capacity, reads_only, no_reserve, argon7, argon19 or pbkdf2",
                ));
            }
        };
        let widths = match env::var("NUAGES_LOGIN_WIDTH") {
            Ok(value) => match value.parse::<usize>() {
                Ok(width @ (12 | 100 | 500 | 1000 | 2000 | 3000)) => vec![width],
                _ => {
                    return Err(Error::Invalid(
                        "select NUAGES_LOGIN_WIDTH=12, 100, 500, 1000, 2000 or 3000",
                    ));
                }
            },
            Err(env::VarError::NotPresent) if profile.is_some() => PAIRED_WIDTHS.to_vec(),
            Err(env::VarError::NotPresent) => DEFAULT_WIDTHS.to_vec(),
            Err(_) => return Err(Error::Invalid("invalid login width")),
        };
        let mixed = match env::var("NUAGES_LOGIN_MIXED").as_deref() {
            Ok("1") => true,
            Err(env::VarError::NotPresent) | Ok("0") => false,
            _ => return Err(Error::Invalid("select NUAGES_LOGIN_MIXED=0 or 1")),
        };
        let prefix = match profile {
            None | Some(Argon2id7MiB) => "$argon2id$v=19$m=7168,t=5,p=1$%",
            Some(Argon2id19MiB) => "$argon2id$v=19$m=19456,t=2,p=1$%",
            Some(Pbkdf2Sha256) => "$pbkdf2-sha256$i=600000,l=32$%",
            _ => return Err(Error::Invalid("unsupported password profile")),
        };
        let app = definition("sqlite")?;
        let paired_queue = widths.iter().copied().max().unwrap_or_default().max(1024);
        let paired_queue =
            u16::try_from(paired_queue).map_err(|_| Error::Invalid("invalid paired width"))?;
        // The unmodified app exercises the production defaults. In paired
        // comparisons, admit an entire burst and keep CPU/queue limits equal.
        let app = match profile {
            None if name == "capacity" => app.accounts(capacity()?),
            None if name == "reads_only" => app.request_write_reserve(0),
            None if name == "no_reserve" => app.request_read_reserve(0).request_write_reserve(0),
            None => app,
            // A profile comparison must not inherit a shorter HTTP budget.
            Some(p) => app.request_wait_timeout(Duration::from_secs(300)).accounts(
                agenda::accounts()
                    .password_profile(p)
                    .password_capacity(4, paired_queue)
                    .password_max_wait(Duration::from_secs(300)),
            ),
        };
        Ok(Self {
            name,
            app,
            prefix,
            widths,
            mixed,
        })
    }
}

struct UserInput {
    name: String,
    id: String,
    password: String,
}

async fn provision(app: &TestApp, count: usize, prefix: &str) -> Result<Vec<UserInput>> {
    let workers = usize::from(app.auth()?.password_snapshot().workers);
    let mut users = Vec::with_capacity(count);
    for base in (0..count).step_by(workers) {
        let mut creating = JoinSet::new();
        for i in base..count.min(base + workers) {
            let auth = app.auth()?.clone();
            creating.spawn(async move {
                let name = format!("reader{i:04}");
                let password = UuidKey::<()>::new_v4()?.to_string();
                let actor = auth.create_user(&name, &password).await?;
                Ok::<_, Error>(UserInput {
                    name,
                    id: actor.public_id().to_string(),
                    password,
                })
            });
        }
        while let Some(result) = creating.join_next().await {
            users.push(result.map_err(|_| Error::Internal)??);
        }
    }
    users.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(app.database_path())
            .read_only(true),
    )
    .await?;
    let matching: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM nuages_user WHERE password_hash LIKE ?")
            .bind(prefix)
            .fetch_one(&mut db)
            .await?;
    assert_eq!(matching, count as i64);
    db.close().await?;
    Ok(users)
}

struct Attempt {
    client: Client,
    prior: String,
    observation: Observation,
    start: Instant,
    end: Instant,
}

impl Attempt {
    async fn check(&mut self, user: &UserInput) -> Result<()> {
        let reply = &self.observation.response;
        let body = reply.json()?;
        let current = self
            .client
            .get("/api/session/")
            .await?
            .expect_status(200)
            .json()?;
        match reply.status() {
            200 => {
                assert!(body["user"]["id"] == user.id && body["user"]["username"] == user.name);
                assert!(body["user"] == current["user"] && body["csrf"] == current["csrf"]);
                assert!(
                    body["csrf"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && s != self.prior)
                );
            }
            503 => {
                assert_eq!(body["code"], "unavailable");
                assert!(current["user"].is_null());
            }
            status => panic!("unexpected login status {status}"),
        }
        Ok(())
    }
}

// Fixed arrivals rather than a sleep after each response. A slow guide or
// an early login refusal must not remove samples from the comparison.
const GUIDE_INTERVAL: Duration = Duration::from_millis(20);
const GUIDE_COUNT: u32 = 250;

struct Probe {
    due: Instant,
    start: Instant,
    end: Instant,
    response: TestResponse,
}

async fn guides(client: &Client, epoch: Instant, expected: &[Value]) -> Result<Vec<Probe>> {
    let mut pending = JoinSet::new();
    for tick in 0..GUIDE_COUNT {
        let due = epoch + GUIDE_INTERVAL * tick;
        if tick > 0 {
            tokio::time::sleep_until(due.into()).await;
        }
        let mut guest = client.clone();
        pending.spawn(async move {
            let start = Instant::now();
            let response = guest.get(GUIDE).await?;
            Ok::<_, Error>(Probe {
                due,
                start,
                end: Instant::now(),
                response,
            })
        });
    }
    let mut samples = Vec::with_capacity(GUIDE_COUNT as usize);
    while let Some(outcome) = pending.join_next().await {
        let sample = outcome.map_err(|_| Error::Internal)??;
        let response = &sample.response;
        match response.status() {
            200 => check_guide(&response.json()?, expected)?,
            503 => assert_eq!(response.json()?["code"], "unavailable"),
            408 => assert_eq!(response.json()?["code"], "request_timeout"),
            status => panic!("unexpected guide status {status}"),
        }
        samples.push(sample);
    }
    assert_eq!(samples.len(), GUIDE_COUNT as usize);
    Ok(samples)
}

fn guide_metrics<'a>(probes: impl Iterator<Item = &'a Probe>) -> Value {
    let samples: Vec<_> = probes.collect();
    let mut statuses = BTreeMap::<u16, usize>::new();
    for p in &samples {
        *statuses.entry(p.response.status()).or_default() += 1;
    }
    let ok = statuses.get(&200).copied().unwrap_or(0);
    let valid = samples.iter().filter(|p| p.response.status() == 200);
    json!({
        "n": samples.len(), "successes": ok, "errors": samples.len() - ok, "statuses": statuses,
        "latency_us": duration_percentiles(samples.iter().map(|p| p.end - p.due)),
        "success_latency_us": duration_percentiles(valid.map(|p| p.end - p.due)),
        "router_us": duration_percentiles(samples.iter().map(|p| p.end - p.start)),
        "lag_us": duration_percentiles(samples.iter().map(|p| p.start - p.due)),
    })
}

async fn measure(
    app: &TestApp,
    profile: &str,
    users: &[UserInput],
    guide: Option<&[Value]>,
) -> Result<()> {
    let width = users.len();
    let gate = Arc::new(Barrier::new(width + 1));
    let mut requests = JoinSet::new();
    for (index, user) in users.iter().enumerate() {
        let mut client = app.client();
        let prior = client.csrf().await?;
        let data = json!({"username":user.name,"password":user.password});
        let trigger = gate.clone();
        requests.spawn(async move {
            trigger.wait().await;
            let start = Instant::now();
            let response = client.post_json(LOGIN, data).await?;
            let end = Instant::now();
            Ok::<_, Error>(Attempt {
                client,
                prior,
                start,
                end,
                observation: Observation {
                    index,
                    response,
                    elapsed: end - start,
                },
            })
        });
    }

    let metrics = app.metrics();
    let mut guest = app.client();
    let quiet = if let Some(expected) = guide {
        check_guide(
            &guest.get(GUIDE).await?.expect_status(200).json()?,
            expected,
        )?;
        let before = metrics.snapshot();
        let samples = guides(&guest, Instant::now(), expected).await?;
        assert_eq!(
            metrics.snapshot().responses - before.responses,
            u64::from(GUIDE_COUNT)
        );
        assert!(samples.iter().all(|p| p.response.status() == 200));
        guide_metrics(samples.iter())
    } else {
        Value::Null
    };
    let mut attempts = Vec::with_capacity(width);
    let auth = app.auth()?;
    let before = auth.password_snapshot();
    let prior = metrics.database_snapshot();
    let prior_admission = metrics.request_snapshot();
    let mut peak_active = 0;
    let mut peak_waiting = 0;
    let old = metrics.snapshot();
    let mut peak_running = 0;
    let mut peak_queued = 0;
    let mut sample = tokio::time::interval(Duration::from_millis(5));
    sample.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let phase = json!({"profile":profile,"width":width,"pid":std::process::id()});
    println!("\nagenda_login_begin {phase}");
    std::io::stdout().flush()?;
    let epoch = Instant::now();
    gate.wait().await;
    let logins = async {
        while !requests.is_empty() {
            tokio::select! {
                result = requests.join_next() => {
                    let result = result.ok_or(Error::Internal)?;
                    attempts.push(result.map_err(|_| Error::Internal)??);
                }
                _ = sample.tick() => {}
            }
            let http = metrics.request_snapshot();
            peak_active = peak_active.max(http.active);
            peak_waiting = peak_waiting.max(http.waiting);
            let live = auth.password_snapshot();
            peak_running = peak_running.max(live.running);
            peak_queued = peak_queued.max(live.queued);
        }
        // Keep the CPU/RSS window tied to the login wave, even if guide
        // sampling continues after the final login has returned.
        println!("agenda_login_end {phase}");
        std::io::stdout().flush()?;
        Ok::<_, Error>(())
    };
    let reads = async {
        match guide {
            Some(expected) => guides(&guest, epoch, expected).await,
            None => Ok(Vec::new()),
        }
    };
    // Issue the first GET before draining already completed logins.
    let (mixed, ()) = tokio::try_join!(biased; reads, logins)?;
    let admission = metrics.request_snapshot();
    assert_eq!((admission.active, admission.waiting), (0, 0));
    assert_eq!(admission.cancelled, prior_admission.cancelled);
    let full = admission.rejected - prior_admission.rejected;
    let expired = admission.timed_out - prior_admission.timed_out;
    let admitted = admission.admitted - prior_admission.admitted;
    assert_eq!(admitted + full + expired, (width + mixed.len()) as u64);
    let after = auth.password_snapshot();
    let pool = metrics.database_snapshot();
    assert_eq!(
        metrics.snapshot().responses - old.responses,
        (width + mixed.len()) as u64
    );
    assert_eq!(
        (pool.failures, pool.cancelled),
        (prior.failures, prior.cancelled)
    );
    assert_eq!(attempts.len(), width);
    let start = attempts
        .iter()
        .map(|a| a.start)
        .min()
        .ok_or(Error::Internal)?;
    let last = attempts
        .iter()
        .map(|a| a.start)
        .max()
        .ok_or(Error::Internal)?;
    let end = attempts
        .iter()
        .map(|a| a.end)
        .max()
        .ok_or(Error::Internal)?;
    let elapsed = end - start;

    // Session checks and a subsequent fresh login are outside the timed wave.
    for attempt in &mut attempts {
        let index = attempt.observation.index;
        attempt.check(&users[index]).await?;
    }
    let samples = || attempts.iter().map(|a| &a.observation);
    let refused = || samples().filter(|s| s.response.status() == 503);
    let rejected = refused().count();
    let successes = width - rejected;
    assert!(successes > 0);
    assert_eq!(after.completed - before.completed, successes as u64);
    let guide_refused = mixed.iter().filter(|p| p.response.status() == 503).count();
    let password_refused = after.rejected - before.rejected + (after.timed_out - before.timed_out);
    assert_eq!(
        password_refused + full + expired,
        (rejected + guide_refused) as u64
    );
    assert_eq!(after.cancelled, before.cancelled);
    assert_eq!((after.running, after.queued), (0, 0));
    if matches!(profile, "argon7" | "argon19" | "pbkdf2") {
        assert_eq!(rejected, 0, "paired comparison requires all sign-ins");
    }
    let next = &users[refused().next().map_or(0, |s| s.index)];
    let retry = login::login(app, &next.name, &next.password).await?;
    let mut report = json!({
        "profile":profile,"width":width,"engine":"sqlite","pool":POOL,
        "successes":successes,"unavailable":rejected,"elapsed_us":elapsed.as_micros(),
        "launch_us":(last-start).as_micros(),
        "successes_per_sec":successes as f64/elapsed.as_secs_f64(),
        "success_latency_us":latency(samples().filter(|s| s.response.status()==200)),
        "rejection_latency_us":latency(refused()),"recovery_us":retry.as_micros(),
        "sampled_running":peak_running,"sampled_queued":peak_queued,
        "admission":{"admitted":admitted,"rejected":full,"timed_out":expired,
            "wait_us":admission.wait_us-prior_admission.wait_us,
            "sampled_active":peak_active,"sampled_waiting":peak_waiting},
        "password":login::activity(before,after),
        "db_acquires":pool.attempts-prior.attempts,"db_wait_us":pool.wait_us-prior.wait_us,
        "db_failures":pool.failures-prior.failures,"db_cancelled":pool.cancelled-prior.cancelled,
    });
    if guide.is_some() {
        report["guide"] = json!({
            "interval_ms": GUIDE_INTERVAL.as_millis(),
            "window_ms": (GUIDE_INTERVAL * GUIDE_COUNT).as_millis(),
            "quiet": quiet,
            "mixed": guide_metrics(mixed.iter()),
            "overlap": guide_metrics(mixed.iter().filter(|p| p.start >= start && p.start < end)),
        });
    }
    println!("agenda_login {report}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "opt-in isolated password profile comparison, see docs/LOAD.md"]
async fn product_logins() -> Result<()> {
    let plan = Plan::select()?;
    let app = plan.app.test().await?;
    let n = *plan.widths.iter().max().ok_or(Error::Internal)?;
    let users = provision(&app, n + WARM, plan.prefix).await?;
    for user in &users[n..] {
        login::login(&app, &user.name, &user.password).await?;
    }
    let guide = if plan.mixed {
        Some(Fixture::seed(&app).await?.guide)
    } else {
        None
    };
    for width in plan.widths {
        measure(&app, plan.name, &users[..width], guide.as_deref()).await?;
    }
    app.close().await
}
