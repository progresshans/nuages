//! Release-candidate comparison on the same rows and policy fixtures used by
//! query_flow. Only counts and durations leave the isolated process.
use super::{ACTOR_FIELDS, CHECKS, Flags, Offer, cursor, feedback, seed};
use crate::isolated;
use nuages::{
    Client, ResourceQuery,
    data::{QueryStats, measure_queries},
    prelude::*,
};
use serde_json::{Value, json};
use std::{sync::atomic::Ordering::Relaxed, time::Instant};

const SAMPLES: usize = 21;
const MODES: [&str; 3] = ["search", "page", "cursor"];

#[derive(Default)]
struct Timing {
    counts: Option<(QueryStats, u64, u64)>,
    nanos: Vec<u128>,
}

struct Probe<'a, Site> {
    client: Client,
    offers: ResourceQuery<'a, Offer, Site>,
    position: String,
    timings: [Timing; 3],
}

impl<'a, Site: 'static> Probe<'a, Site>
where
    Offer: Policy<Site>,
{
    async fn new(app: &Application, tx: &'a mut Transaction, key: &CursorKey) -> Result<Self> {
        let mut offers = tx
            .resource_for::<Offer, Site>("catalog.feedback")?
            .filter_expr(Offer::MEMO.contains("review"));
        let position = cursor::position(&mut offers, key).await?;
        Ok(Self {
            client: app.client(),
            offers,
            position,
            timings: Default::default(),
        })
    }

    async fn sample(&mut self, mode: usize, key: &CursorKey, expected: &Value) -> Result<()> {
        ACTOR_FIELDS.store(0, Relaxed);
        CHECKS.store(0, Relaxed);
        let start = Instant::now();
        let (result, stats) = measure_queries(async {
            let actual = match MODES[mode] {
                "search" => {
                    let mut body = self
                        .client
                        .get("/offer-feedback/?q=review&page=200")
                        .await?
                        .expect_status(200)
                        .json()?;
                    (
                        body["items"].take(),
                        body["has_next"].as_bool() == Some(true),
                    )
                }
                "page" => {
                    let rows = self.offers.page(200).await?;
                    (Value::Array(rows.items), rows.has_next)
                }
                "cursor" => {
                    let rows = self.offers.cursor_page(key, Some(&self.position)).await?;
                    (Value::Array(rows.items), rows.next.is_some())
                }
                _ => return Err(Error::Internal),
            };
            Ok(actual)
        })
        .await;
        let elapsed = start.elapsed().as_nanos();
        let (items, more) = result?;
        assert!(more && items == *expected, "unexpected listing page");
        assert_eq!(stats.statements, stats.fetches);
        let counts = (stats, ACTOR_FIELDS.load(Relaxed), CHECKS.load(Relaxed));
        let timing = &mut self.timings[mode];
        // The first visit warms the connection and validates its shape.
        if let Some(prior) = timing.counts.replace(counts) {
            assert_eq!(prior, counts);
            timing.nanos.push(elapsed);
        }
        Ok(())
    }

    fn report(self, engine: &str, policy: &str) {
        for (mode, timing) in MODES.into_iter().zip(self.timings) {
            timing.report(engine, policy, mode);
        }
    }
}

impl Timing {
    fn report(mut self, engine: &str, policy: &str, mode: &str) {
        let (stats, actor_fields, callbacks) = self.counts.unwrap();
        assert_eq!(self.nanos.len(), SAMPLES);
        self.nanos.sort_unstable();
        let record = json!({
            "engine":engine, "mode":mode, "policy":policy, "page":200, "items":20,
            "has_next":true, "n":SAMPLES, "statements":stats.statements,
            "rows":stats.rows_returned, "actor_fields":actor_fields, "callbacks":callbacks,
            "median_ns":self.nanos[SAMPLES/2],
            "p95_ns":self.nanos[(95*SAMPLES).div_ceil(100)-1],
        });
        println!("NUAGES_LISTING {record}");
    }
}

fn measured_offers<Site: 'static>() -> Resource<Offer, Site>
where
    Offer: Policy<Site>,
{
    let offers = feedback::<Site>();
    #[cfg(feature = "html")]
    let offers = offers.admin(
        Admin::at("/admin/offers/")
            .read_only()
            .column(Offer::TITLE)
            .column(Offer::MEMO),
    );
    offers
}

#[cfg(feature = "html")]
async fn admin_client(app: &Application, username: &str) -> Result<Client> {
    let user = app.test_user(username).await.expect("new staff fixture");
    app.auth()?
        .provision_staff(user.id(), username, "catalog.review")
        .await
        .expect("staff permission");
    Ok(user.login().await.expect("staff login"))
}

#[cfg(feature = "html")]
async fn sample_admin(client: &mut Client, timing: &mut Timing, expected: &Value) -> Result<()> {
    ACTOR_FIELDS.store(0, Relaxed);
    CHECKS.store(0, Relaxed);
    let start = Instant::now();
    let (response, stats) = measure_queries(client.get("/admin/offers/?q=review&page=200")).await;
    let elapsed = start.elapsed().as_nanos();
    let response = response?.expect_status(200);
    let html = response.text()?;
    let mut rest = html;
    for row in expected.as_array().unwrap() {
        let title = row["title"].as_str().unwrap();
        rest = rest
            .split_once(title)
            .expect("expected staff page title in order")
            .1;
    }
    assert_eq!(html.matches("prod-").count(), 20);
    assert!(html.contains("rel=\"next\"") && html.contains("page=201"));
    assert!(!html.contains("internal"));
    let counts = (stats, ACTOR_FIELDS.load(Relaxed), CHECKS.load(Relaxed));
    if let Some(before) = timing.counts.replace(counts) {
        assert_eq!(before, counts);
    }
    timing.nanos.push(elapsed);
    Ok(())
}

#[tokio::test]
#[ignore = "manual release workloads on a fresh ./db database"]
async fn page_200() -> Result<()> {
    let url = isolated::database_url()?;
    let engine = std::env::var("NUAGES_TEST_ENGINE").unwrap();
    let root = tempfile::tempdir()?;
    let project = || {
        let app = App::new("Catalog")
            // This measures staff reads, including session resolution. With
            // a sliding deadline crossing a second would add a renewal UPDATE
            // to only some samples. Cap the idle time at the absolute limit.
            .accounts(Accounts::username().session_lifetime(3600, 3600))
            .connections(2)
            .database_url(&url);
        #[cfg(not(feature = "html"))]
        let app = app.api_only();
        app
    };
    let initial = project().model::<Offer>().project(root.path())?;
    initial.migrations().make()?;
    initial.migration_command("apply").await?;
    let app = initial.start().await?;
    seed(&app).await?;
    app.close().await;

    let published = project()
        .mount(measured_offers::<()>())
        .project(root.path())?;
    if published.migrations().make()?.is_some() {
        published.migration_command("apply").await?;
    }
    let callbacks = published.start().await?;
    let flags = project()
        .mount(measured_offers::<Flags>())
        .project(root.path())?
        .start()
        .await?;
    let key = CursorKey::generate()?;
    let mut left = callbacks.snapshot().await?;
    let mut right = flags.snapshot().await?;
    let mut rust = Probe::<()>::new(&callbacks, &mut left, &key).await?;
    let mut sql = Probe::<Flags>::new(&flags, &mut right, &key).await?;
    let expected = Value::Array(
        (3..=4802)
            .rev()
            .filter(|id| id % 8 != 0)
            .skip(199 * 20)
            .take(20)
            .map(|id| {
                json!({
                    "id":id.to_string(), "title":format!("prod-{:04}", id - 1),
                    "enabled":true, "memo":"review", "memo_public":true,
                })
            })
            .collect(),
    );
    for round in 0..=SAMPLES {
        for slot in 0..MODES.len() {
            let mode = (slot + round) % MODES.len();
            if round % 2 == 0 {
                rust.sample(mode, &key, &expected).await?;
                sql.sample(mode, &key, &expected).await?;
            } else {
                sql.sample(mode, &key, &expected).await?;
                rust.sample(mode, &key, &expected).await?;
            }
        }
    }
    rust.report(&engine, "callback");
    sql.report(&engine, "sql");
    left.commit().await?;
    right.commit().await?;
    #[cfg(feature = "html")]
    {
        // Account provisioning and login are outside the timed requests.
        // Include the actual session, role checks and HTML in each sample.
        let mut dynamic = admin_client(&callbacks, "callbackstaff").await?;
        let mut declared = admin_client(&flags, "flagstaff").await?;
        // Exercise each complete route once before collecting samples.
        sample_admin(&mut dynamic, &mut Timing::default(), &expected).await?;
        sample_admin(&mut declared, &mut Timing::default(), &expected).await?;
        let mut a = Timing::default();
        let mut b = Timing::default();
        for round in 0..SAMPLES {
            if round % 2 == 0 {
                sample_admin(&mut dynamic, &mut a, &expected).await?;
                sample_admin(&mut declared, &mut b, &expected).await?;
            } else {
                sample_admin(&mut declared, &mut b, &expected).await?;
                sample_admin(&mut dynamic, &mut a, &expected).await?;
            }
        }
        let left = a.counts.as_ref().unwrap();
        let right = b.counts.as_ref().unwrap();
        assert_eq!(left.0.rows_returned - right.0.rows_returned, 4573 - 21);
        assert_eq!(left.2, 4573);
        assert_eq!(right.2, 0);
        a.report(&engine, "callback", "admin");
        b.report(&engine, "sql", "admin");
    }
    callbacks.close().await;
    flags.close().await;
    Ok(())
}
