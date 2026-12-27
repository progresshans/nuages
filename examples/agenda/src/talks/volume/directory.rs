//! An opt-in measurement of the existing editor directory. Run one engine at
//! a time through ./db test. No global tracing subscriber or wall-time gate.
use super::*;
use nuages::data::measure_queries;
use serde_json::Value;
use std::time::{Duration, Instant};

#[path = "../../../../../crates/nuages/tests/support/isolated.rs"]
mod isolated;

const TALKS: i64 = 8192;
const SAMPLES: usize = 41;

#[derive(Default)]
struct Times {
    fetch: Vec<Duration>,
    shape: Vec<Duration>,
    encode: Vec<Duration>,
}

impl Times {
    fn record<T>(
        &mut self,
        start: Instant,
        rows: Vec<T>,
        map: impl Fn(T) -> Summary,
    ) -> Result<Vec<u8>> {
        self.fetch.push(start.elapsed());
        let start = Instant::now();
        let items: Vec<_> = rows.into_iter().map(map).collect();
        self.shape.push(start.elapsed());
        let start = Instant::now();
        let bytes = serde_json::to_vec(&items)?;
        self.encode.push(start.elapsed());
        Ok(bytes)
    }

    fn report(self) -> Value {
        fn quantiles(mut data: Vec<Duration>) -> Value {
            // The initial pair was a warm-up.
            assert_eq!(data.len(), SAMPLES + 1);
            data.remove(0);
            data.sort_unstable();
            json!({"median_ns":data[SAMPLES / 2].as_nanos(), "p95_ns":data[(95*SAMPLES).div_ceil(100) - 1].as_nanos()})
        }
        json!({"fetch":quantiles(self.fetch),"summary":quantiles(self.shape),"json":quantiles(self.encode)})
    }
}

#[tokio::test]
#[ignore = "run through ./db test with NUAGES_TEST_ENGINE and --nocapture"]
async fn profile() -> Result<()> {
    let root = tempfile::tempdir()?;
    let key = CursorKey::generate()?;
    let project = crate::app()
        .route(talk_directory(CursorKey::generate()?))
        .connections(1)
        .database_url(&isolated::database_url()?)
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = seed(&app, TALKS).await?;
    let path = "/api/events/1/talks/";
    app.test_user("guest_reader")
        .await?
        .login()
        .await?
        .get(path)
        .await?
        .expect_status(403);
    let staff = app
        .auth()?
        .find_user(STAFF)
        .await?
        .key_for::<User>()
        .ok_or(Error::Forbidden)?;
    let mut tx = management(app.snapshot_for(staff).await?)?;
    let q = directory_query(Key::new(1)?, None, None)?;
    assert_eq!(tx.count(&q).await?, TALKS);
    let t = Talk::cols();
    let selected = q.project((t.id, t.title, t.price_usd));
    let listing = q.project((t.id, t.title, t.price_usd, t.track, t.capacity, t.remaining));

    // Explain the actual directory projection and bindings, separately from
    // the work it measures. No predicate, token or row body goes to stdout.
    let plan = listing
        .explain_cursor(&mut tx, &key, None, PAGE_SIZE)
        .await?;
    let (rows, cursor) = measure_queries(listing.cursor_page(&mut tx, &key, None, PAGE_SIZE)).await;
    let rows = rows?;
    assert!(rows.next.is_some());
    let expected: Vec<_> = rows.items.into_iter().map(Listing::from).collect();
    let (models, full) = measure_queries(tx.page(&q, 1, PAGE_SIZE)).await;
    let (projection, narrow) = measure_queries(selected.page(&mut tx, 1, PAGE_SIZE)).await;
    assert!(models?.has_next && projection?.has_next);
    for stats in [full, narrow, cursor] {
        assert_eq!(
            (stats.statements, stats.rows_returned),
            (1, u64::from(PAGE_SIZE) + 1)
        );
    }
    let mut materialized = Times::default();
    let mut projected = Times::default();
    let expected_summary =
        serde_json::to_vec(&expected.iter().map(|x| &x.talk).collect::<Vec<_>>())?;
    for round in 0..=SAMPLES {
        for select in [round % 2 == 0, round % 2 != 0] {
            let start = Instant::now();
            let json = if select {
                let page = selected.page(&mut tx, 1, PAGE_SIZE).await?;
                projected.record(start, page.items, |(id, title, price)| {
                    Summary::new(id, title, price)
                })?
            } else {
                let page = tx.page(&q, 1, PAGE_SIZE).await?;
                materialized.record(start, page.items, |row| {
                    Summary::new(row.id, row.title, row.price_usd)
                })?
            };
            assert_eq!(json, expected_summary);
        }
    }
    tx.commit().await?;
    let (response, request) = measure_queries(client.get(path)).await;
    let response = response?.expect_status(200);
    let body = response.json()?;
    assert_eq!(body["items"], serde_json::to_value(expected)?);
    assert!(body["next"].is_string());
    let result = json!({
        "engine":env::var("NUAGES_TEST_ENGINE").unwrap(),
        "plan":plan,"talks":TALKS,"page_size":PAGE_SIZE,"samples":SAMPLES,
        "request":{"statements":request.statements,"fetches":request.fetches,"rows":request.rows_returned,"bytes":response.bytes().len()},
        "cursor":{"statements":cursor.statements,"rows":cursor.rows_returned},
        "summary_bytes":expected_summary.len(),"model":materialized.report(),"projection":projected.report()
    });
    println!("NUAGES_DIRECTORY {result}");
    app.close().await;
    Ok(())
}
