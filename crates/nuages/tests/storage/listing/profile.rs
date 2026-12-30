//! Release-candidate comparison on the same rows and policy fixtures used by
//! query_flow. Only counts and durations leave the isolated process.
use super::{ACTOR_FIELDS, CHECKS, Flags, Masks, Offer, cursor, register, seed};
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
        for (mode, mut timing) in MODES.into_iter().zip(self.timings) {
            let (stats, actor_fields, callbacks) = timing.counts.unwrap();
            assert_eq!(timing.nanos.len(), SAMPLES);
            timing.nanos.sort_unstable();
            let record = json!({
                "engine":engine, "mode":mode, "policy":policy, "page":200, "items":20,
                "has_next":true, "n":SAMPLES, "statements":stats.statements,
                "rows":stats.rows_returned, "actor_fields":actor_fields, "callbacks":callbacks,
                "median_ns":timing.nanos[SAMPLES/2],
                "p95_ns":timing.nanos[(95*SAMPLES).div_ceil(100)-1],
            });
            println!("NUAGES_LISTING {record}");
        }
    }
}

#[tokio::test]
#[ignore = "manual release workloads on a fresh ./db database"]
async fn page_200() -> Result<()> {
    let url = isolated::database_url()?;
    let engine = std::env::var("NUAGES_TEST_ENGINE").unwrap();
    let root = tempfile::tempdir()?;
    let project = |published, masks| {
        let app = App::new("Catalog")
            .api_only()
            .accounts(Accounts::username())
            .connections(2)
            .database_url(&url);
        register(app, published, masks).project(root.path())
    };
    let initial = project(false, Masks::Columns)?;
    initial.migrations().make()?;
    initial.migration_command("apply").await?;
    let app = initial.start().await?;
    seed(&app).await?;
    app.close().await;

    let published = project(true, Masks::Columns)?;
    if published.migrations().make()?.is_some() {
        published.migration_command("apply").await?;
    }
    let callbacks = published.start().await?;
    let flags = project(true, Masks::Flags)?.start().await?;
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
    callbacks.close().await;
    flags.close().await;
    Ok(())
}
