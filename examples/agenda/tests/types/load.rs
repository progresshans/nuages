//! Run alone. A global subscriber includes SQLx events from SQLite's thread.
//! Neither the subscriber nor the output touches statement text or user data.
use agenda::Reservation;
use nuages::{Client, TestResponse, prelude::*};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{sync::Barrier, task::JoinSet};
use tracing_subscriber::prelude::*;

use super::isolated;

#[path = "load/comparison.rs"]
mod comparison;
#[path = "load/login.rs"]
mod login;

const POOL: u32 = 4;
const PEAK: usize = 12;
const LOGIN: &str = "/api/auth/login/";
const GUIDE: &str = "/api/guide/jazz/";
const RESERVE: &str = "/api/reservations/";

struct Queries(Arc<AtomicU64>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Queries {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct Fixture {
    staff: Vec<Client>,
    credentials: Vec<Value>,
    guide: Vec<Value>,
    report: String,
    performance: String,
}

impl Fixture {
    async fn seed(app: &Application) -> Result<Self> {
        let mut credentials = Vec::new();
        for i in 0..PEAK {
            let name = format!("desk{i}");
            let password = UuidKey::<()>::new_v4()?.to_string();
            let actor = app.auth()?.create_user(&name, &password).await?;
            app.auth()?
                .provision_staff(actor.id, "organizers", "agenda.manage")
                .await?;
            credentials.push(json!({"username":name, "password":password}));
        }
        let mut staff = Vec::new();
        for account in &credentials {
            let mut client = app.client();
            client
                .post_json(LOGIN, account.clone())
                .await?
                .expect_status(200);
            client.csrf().await?;
            staff.push(client);
        }

        let desk = &mut staff[0];
        let mut guide = Vec::new();
        for i in 0..24 {
            let visible = i % 3 == 0;
            let title = format!("Concert {i}");
            let event = desk
                .post_json(
                    "/api/events/",
                    json!({
                        "title":title,"room":"A","note":"staff only",
                        "track":if i % 3 == 1 {"folk"} else {"jazz"},
                        "approved":i % 3 != 2
                    }),
                )
                .await?
                .expect_status(201)
                .json()?;
            if visible {
                guide.push(json!({"title":title,"id":event["id"],"room":"A","seats":null}));
            }
        }
        let event = guide[0]["id"].as_str().ok_or(Error::Storage)?;
        let report = format!("/api/events/{event}/report/");
        for i in 0..4 {
            let talk = desk
                .post_json(
                    &format!("/api/events/{event}/talks/"),
                    json!({
                        "title":format!("Talk {i}"),"track":"main","price_usd":"7.50","capacity":4
                    }),
                )
                .await?
                .expect_status(201)
                .json()?;
            let talk = talk["id"].as_str().ok_or(Error::Storage)?;
            for badge in ["east", "west"] {
                desk.post_json(
                    &format!("/api/talks/{talk}/admissions/"),
                    json!({"badge":badge}),
                )
                .await?
                .expect_status(201);
            }
        }
        let show = desk
            .post_json(
                "/api/performances/",
                json!({
                    "event":event,"day":"2027-01-02","doors_at":"15:00"
                }),
            )
            .await?
            .expect_status(201)
            .json()?;
        let performance = show["id"].as_str().ok_or(Error::Storage)?.to_owned();
        Ok(Self {
            staff,
            credentials,
            guide,
            report,
            performance,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Guide,
    Report,
    Reserve,
    Login,
}

fn seat(width: usize, index: usize) -> String {
    // Two distinct staff members contend for each seat, even at peak load.
    format!("C-{width}-{}", index / 2)
}

struct Observation {
    index: usize,
    elapsed: Duration,
    response: TestResponse,
}

impl Fixture {
    async fn wave(
        &self,
        case: Case,
        clients: &mut Vec<Client>,
        width: usize,
        offset: usize,
        out: &mut Vec<Observation>,
    ) -> Result<Duration> {
        let gate = Arc::new(Barrier::new(width));
        let mut requests = JoinSet::new();
        for (i, mut client) in clients.drain(..width).enumerate() {
            let gate = gate.clone();
            let index = offset + i;
            let (path, body) = match case {
                Case::Guide => (GUIDE.to_owned(), None),
                Case::Report => (self.report.clone(), None),
                Case::Login => (
                    LOGIN.to_owned(),
                    Some(self.credentials[index % PEAK].clone()),
                ),
                Case::Reserve => (
                    RESERVE.to_owned(),
                    Some(json!({
                        "performance":self.performance,"seat":seat(width,index),"pickup_day":"2027-01-02",
                        "pickup_at":"14:45","booked_at":"2027-01-01T21:05:15+09:00","price_usd":"42.50"
                    })),
                ),
            };
            requests.spawn(async move {
                gate.wait().await;
                let start = Instant::now();
                let response = match body {
                    Some(value) => client.post_json(&path, value).await,
                    None => client.get(&path).await,
                };
                (client, index, start, Instant::now(), response)
            });
        }
        // Take the span of the actual requests, excluding the delay between
        // batches and the parent task waking up to consume their results.
        let mut bounds: Option<(Instant, Instant)> = None;
        while let Some(result) = requests.join_next().await {
            let (client, index, start, end, response) = result.map_err(|_| Error::Internal)?;
            bounds = Some(match bounds {
                None => (start, end),
                Some((first, last)) => (first.min(start), last.max(end)),
            });
            clients.push(client);
            out.push(Observation {
                index,
                elapsed: end - start,
                response: response?,
            });
        }
        let (first, last) = bounds.ok_or(Error::Internal)?;
        Ok(last - first)
    }
}

fn latency<'a>(samples: impl Iterator<Item = &'a Observation>) -> Value {
    duration_percentiles(samples.map(|o| o.elapsed))
}

fn duration_percentiles(samples: impl Iterator<Item = Duration>) -> Value {
    let mut values: Vec<_> = samples.map(|d| d.as_micros()).collect();
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_unstable();
    let at = |percent: usize| values[(values.len() * percent).div_ceil(100) - 1];
    json!({"p50":at(50),"p95":at(95),"p99":at(99)})
}

fn check_guide(body: &Value, expected: &[Value]) -> Result<()> {
    let rows = body["items"].as_array().ok_or(Error::Storage)?;
    assert!(rows.len() == expected.len() && expected.iter().all(|event| rows.contains(event)));
    Ok(())
}

// Each successful reservation must be present exactly once with its own audit.
type Receipts = BTreeMap<String, (String, String)>;

impl Fixture {
    fn validate(
        &self,
        samples: &[Observation],
        width: usize,
        case: Case,
        receipts: &mut Receipts,
    ) -> Result<()> {
        let mut success = 0;
        for sample in samples {
            let r = &sample.response;
            let body = r.json()?;
            let i = sample.index;
            match (case, r.status()) {
                (Case::Guide, 200) => check_guide(&body, &self.guide)?,
                (Case::Report, 200) => {
                    assert_eq!(body["attendees"], 2);
                    assert_eq!(body["admissions"], 8);
                    assert_eq!(body["total_usd"], "60.00");
                    let rows = body["items"].as_array().ok_or(Error::Storage)?;
                    assert!(
                        rows.len() == 4
                            && rows
                                .iter()
                                .all(|t| t["remaining"] == 2 && t["price_rank"] == 1)
                    );
                }
                (Case::Reserve, 201) => {
                    let key = seat(width, i);
                    assert_eq!(body["seat"], key);
                    assert_eq!(body["performance"], self.performance);
                    assert_eq!(body["confirmed"], false);
                    let id = body["id"].as_str().ok_or(Error::Storage)?;
                    let request = r.header("x-request-id").ok_or(Error::Storage)?;
                    assert!(
                        receipts
                            .insert(key, (id.to_owned(), request.to_owned()))
                            .is_none()
                    );
                }
                (Case::Reserve, 409) => {
                    assert_eq!(body["code"], "duplicate");
                    continue;
                }
                (Case::Login, 200) => {
                    assert!(body["user"]["username"] == self.credentials[i % PEAK]["username"]);
                    assert!(body["csrf"].as_str().is_some_and(|v| !v.is_empty()));
                }
                // Peak login pressure may reach the password queue's admission limit.
                (Case::Login, 503) if width == PEAK => {
                    assert_eq!(body["code"], "unavailable");
                    continue;
                }
                (_, status) => panic!("unexpected HTTP status {status}"),
            }
            success += 1;
        }
        assert!(success > 0);
        if case == Case::Reserve {
            assert_eq!(success * 2, samples.len());
        }
        Ok(())
    }

    async fn reconcile(&mut self, app: &Application, mut receipts: Receipts) -> Result<()> {
        for page in 1.. {
            let body = self.staff[0]
                .get(&format!("{RESERVE}?page={page}"))
                .await?
                .expect_status(200)
                .json()?;
            let rows = body["items"].as_array().ok_or(Error::Storage)?;
            assert!(!rows.is_empty());
            for row in rows {
                let key = row["seat"].as_str().ok_or(Error::Storage)?;
                let (id, request) = receipts.remove(key).expect("unexpected or duplicate seat");
                assert_eq!(row["id"], id);
                let booking = id.parse::<UuidKey<Reservation>>()?;
                let audit = app.audit_key("agenda.reservations", booking).await?;
                assert_eq!(audit.len(), 1);
                assert_eq!(audit[0].request_id, request);
            }
            if !body["has_next"].as_bool().ok_or(Error::Storage)? {
                break;
            }
        }
        assert!(receipts.is_empty());
        Ok(())
    }
}

struct Run<'a> {
    app: &'a Application,
    queries: &'a AtomicU64,
    engine: &'a str,
    receipts: Receipts,
}

impl Run<'_> {
    async fn measure(&mut self, f: &mut Fixture, case: Case, width: usize) -> Result<()> {
        let (name, n) = match case {
            Case::Guide => ("guide", 120),
            Case::Report => ("report", 120),
            Case::Reserve => ("reserve", 120),
            Case::Login => ("login", 24),
        };
        let mut clients = match case {
            Case::Report | Case::Reserve => std::mem::take(&mut f.staff),
            Case::Guide => (0..width).map(|_| self.app.client()).collect(),
            Case::Login => {
                // One new guest session per attempt. Obtain CSRF outside timing.
                let mut guests = Vec::new();
                for _ in 0..n + width {
                    let mut client = self.app.client();
                    client.csrf().await?;
                    guests.push(client);
                }
                guests
            }
        };
        let mut samples = Vec::with_capacity(n);
        f.wave(case, &mut clients, width, n, &mut samples).await?;
        f.validate(&samples, width, case, &mut self.receipts)?;
        samples.clear();

        let metrics = self.app.metrics();
        let auth = self.app.auth()?;
        let credentials = auth.password_snapshot();
        let before = metrics.snapshot();
        let prior = metrics.database_snapshot();
        let initial = self.queries.load(Ordering::Relaxed);
        let mut elapsed = Duration::ZERO;
        for i in (0..n).step_by(width) {
            elapsed += f.wave(case, &mut clients, width, i, &mut samples).await?;
        }
        let queries = self.queries.load(Ordering::Relaxed) - initial;
        let pool = metrics.database_snapshot();
        let after = metrics.snapshot();
        let activity = auth.password_snapshot();
        let rejections =
            activity.rejected - credentials.rejected + (activity.timed_out - credentials.timed_out);

        assert_eq!(samples.len(), n);
        let mut statuses = BTreeMap::new();
        for sample in &samples {
            *statuses.entry(sample.response.status()).or_insert(0usize) += 1;
        }
        let successes =
            statuses.get(&200).copied().unwrap_or(0) + statuses.get(&201).copied().unwrap_or(0);
        let conflicts = if case == Case::Reserve {
            statuses.get(&409).copied().unwrap_or(0)
        } else {
            0
        };
        let errors = n - successes - conflicts;
        let computations = if case == Case::Login { successes } else { 0 };
        assert_eq!(
            activity.completed - credentials.completed,
            computations as u64
        );
        assert_eq!(activity.cancelled, credentials.cancelled);
        let failed = pool.failures - prior.failures;
        let cancelled = pool.cancelled - prior.cancelled;
        println!(
            "agenda_load {}",
            json!({
                "engine":self.engine,"pool":POOL,"concurrency":width,"operation":name,"n":n,
                "statuses":statuses,"conflicts":conflicts,"errors":errors,
                "password_rejections":rejections,
                "password":login::activity(credentials, activity),
                "rejection_latency_us":latency(samples.iter().filter(|s| s.response.status() == 503)),
                "error_pct":100.0*errors as f64/n as f64,
                "latency_us": latency(samples.iter()),
                "success_latency_us": latency(samples.iter().filter(|s| matches!(s.response.status(), 200 | 201))),
                "requests_per_sec":n as f64/elapsed.as_secs_f64(),
                "successes_per_sec":successes as f64/elapsed.as_secs_f64(),
                "sqlx_queries":queries,"db_acquires":pool.attempts-prior.attempts,
                "db_wait_us":pool.wait_us-prior.wait_us,"db_failures":failed,"db_cancelled":cancelled
            })
        );
        assert_eq!(after.responses - before.responses, n as u64);
        // Account for every rejected login. An unrelated 503 must fail this run.
        assert_eq!(rejections, statuses.get(&503).copied().unwrap_or(0) as u64);
        assert!(queries > 0 && pool.attempts > prior.attempts);
        assert_eq!((failed, cancelled), (0, 0));
        f.validate(&samples, width, case, &mut self.receipts)?;
        if matches!(case, Case::Report | Case::Reserve) {
            f.staff = clients;
        }
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run alone on a private database, see docs/LOAD.md"]
async fn concurrent_agenda() -> Result<()> {
    let selected = env::var("NUAGES_TEST_ENGINE");
    let engine = match selected.as_deref() {
        Err(env::VarError::NotPresent) | Ok("sqlite") => "sqlite",
        Ok(engine @ ("pg" | "mysql")) => engine,
        _ => {
            return Err(Error::Invalid(
                "select sqlite, pg or mysql for the workload",
            ));
        }
    };
    let counter = Arc::new(AtomicU64::new(0));
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry().with(Queries(counter.clone())),
    )
    .expect("run the workload alone");
    let root = tempfile::tempdir()?;
    let project = definition(engine)?.project(root.path())?;
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut fixture = Fixture::seed(&app).await?;
    let mut run = Run {
        app: &app,
        queries: &counter,
        engine,
        receipts: Receipts::new(),
    };
    for case in [Case::Guide, Case::Report, Case::Reserve, Case::Login] {
        for width in [2, PEAK] {
            run.measure(&mut fixture, case, width).await?;
        }
    }
    fixture.reconcile(&app, run.receipts).await?;
    app.close().await;
    login::exercise(root.path(), engine, &fixture.guide).await
}

fn definition(engine: &str) -> Result<App> {
    let app = agenda::app().connections(POOL);
    match engine {
        "sqlite" => Ok(app),
        "pg" | "mysql" => Ok(app.database_url(&isolated::database_url()?)),
        _ => Err(Error::Invalid(
            "select sqlite, pg or mysql for the workload",
        )),
    }
}
