//! Run alone. Driver events include the SQLite worker and transaction control.
//! Use the scoped statement counts for comparing application queries instead.
mod bulk;
mod spending;

use std::{
    collections::HashSet,
    env,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

use nuages::{
    Client, TestResponse,
    data::{QueryStats, measure_queries},
    prelude::*,
};
use serde_json::{Value, json};
use shop_app::models::{Product, Purchase};
use tracing_subscriber::prelude::*;

use super::{Fixture, isolated, login, product};

const PRODUCTS: usize = 20;
const STOCK: i64 = 100;
// One warm-up and nine observations for each of the two basket sizes.
// Together they fill one order page, without additional setup orders.
const RUNS: usize = 10;

struct Queries(Arc<AtomicUsize>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Queries {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct Sample {
    stats: QueryStats,
    driver_events: usize,
    response_bytes: usize,
    micros: u128,
}

#[derive(Default)]
struct Samples(Vec<Sample>);

impl Samples {
    async fn request(
        &mut self,
        counter: &AtomicUsize,
        request: impl Future<Output = Result<TestResponse>>,
        expected: u16,
    ) -> Result<Value> {
        counter.store(0, Ordering::SeqCst);
        let start = Instant::now();
        let (response, stats) = measure_queries(request).await;
        let micros = start.elapsed().as_micros();
        let driver_events = counter.swap(0, Ordering::SeqCst);
        let response = response?.expect_status(expected);
        if driver_events == 0 || stats.statements == 0 {
            return Err(Error::Schema(
                "No measured database work for this request".into(),
            ));
        }
        self.0.push(Sample {
            stats,
            driver_events,
            response_bytes: response.bytes().len(),
            micros,
        });
        response.json()
    }

    // The comparison concerns result fetches. A request can also issue a
    // session renewal UPDATE independently of the shape of the order list.
    fn report(self, engine: &str, operation: &str, size: usize) -> u128 {
        let samples = &self.0[1..];
        let n = samples.len();
        let median = |value: fn(&Sample) -> u128| {
            let mut values: Vec<_> = samples.iter().map(value).collect();
            values.sort_unstable();
            values[n / 2]
        };
        let statements = median(|s| s.stats.statements.into());
        let fetches = median(|s| s.stats.fetches.into());
        println!(
            "shop engine={engine} operation={operation} size={size} n={n} statements_median={statements} statements_min={} statements_max={} fetches_median={fetches} returned_median={} affected_median={} bytes_median={} sqlx_events_median={} latency_median_us={}",
            samples.iter().map(|s| s.stats.statements).min().unwrap(),
            samples.iter().map(|s| s.stats.statements).max().unwrap(),
            median(|s| s.stats.rows_returned.into()),
            median(|s| s.stats.rows_affected.into()),
            median(|s| s.response_bytes as u128),
            median(|s| s.driver_events as u128),
            median(|s| s.micros),
        );
        fetches
    }
}

async fn catalog(
    app: &Application,
    f: &Fixture,
    products: &Query<Product>,
) -> Result<Vec<Product>> {
    let mut tx = f.tx(app).await?;
    for id in [f.notebook, f.pen] {
        tx.update(products, id, None, vec![Product::STOCK.set(STOCK)])
            .await?;
    }
    for i in 2..PRODUCTS {
        tx.insert(product(
            &format!("ITEM-{i}"),
            STOCK,
            400 + 37 * i as i64,
            "KRW",
        ))
        .await?;
    }
    let rows = tx.all(products).await?;
    assert_eq!(rows.len(), PRODUCTS);
    tx.commit().await?;
    Ok(rows)
}

struct Order {
    input: Value,
    receipt: Value,
}

async fn list(
    counter: &AtomicUsize,
    buyer: &mut Client,
    path: &str,
    orders: &[Order],
) -> Result<Samples> {
    let mut samples = Samples::default();
    for _ in 0..RUNS {
        let page = samples.request(counter, buyer.get(path), 200).await?;
        assert_eq!(page["page"], 1);
        assert_eq!(page["has_next"], false);
        let items = page["items"].as_array().ok_or(Error::Storage)?;
        assert_eq!(items.len(), orders.len());
        for (item, saved) in items.iter().zip(orders.iter().rev()) {
            assert!(
                item == &saved.receipt,
                "list changed a purchase or its lines"
            );
        }
    }
    Ok(samples)
}

#[tokio::test]
#[ignore = "run alone with --ignored workload:: --nocapture"]
async fn order_and_replay_by_basket_size() -> Result<()> {
    let mut definition = shop_app::app()
        .model::<bulk::ImportItem>()
        .route(spending::reference())
        .connections(1);
    let selected = env::var("NUAGES_TEST_ENGINE");
    let engine = match selected.as_deref() {
        Err(env::VarError::NotPresent) | Ok("sqlite") => "sqlite",
        Ok(engine @ ("pg" | "mysql")) => {
            definition = definition.database_url(&isolated::database_url()?);
            engine
        }
        _ => {
            return Err(Error::Schema(
                "Select sqlite, pg or mysql for the workload".into(),
            ));
        }
    };
    let counter = Arc::new(AtomicUsize::new(0));
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry().with(Queries(counter.clone())),
    )
    .expect("run the workload alone");

    let root = tempfile::Builder::new().rand_bytes(32).tempdir()?;
    let password = root
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::Internal)?;
    let project = definition.project(root.path())?;
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let f = Fixture::seed(&app, password).await?;
    let products = Query::new(Filter::all()).order_by(|row| row.id.asc());
    let original = catalog(&app, &f, &products).await?;
    let mut buyer = login(&app, "buyer", password).await?;
    buyer.csrf().await?;
    let path = format!("/api/organizations/{}/orders/", f.org);

    let mut creates = [Samples::default(), Samples::default()];
    let mut replays = [Samples::default(), Samples::default()];
    let mut orders = Vec::new();
    let mut ids = HashSet::new();
    let mut demand = [0_i64; PRODUCTS];
    let mut list_one = Samples::default();
    let mut line_count = 0;
    for round in 0..RUNS {
        for (case, size) in [1, PRODUCTS].into_iter().enumerate() {
            let mut lines = Vec::new();
            let mut expected = Vec::new();
            let mut total = 0_i64;
            for (index, p) in original[..size].iter().enumerate() {
                let quantity = 1 + ((round + index) % 3) as i64;
                let subtotal = p.price_minor * quantity;
                total += subtotal;
                demand[index] += quantity;
                lines.push(json!({"product_id":p.id,"quantity":quantity.to_string()}));
                expected.push(json!({
                    "product_id":p.id,"code":p.code,"name":p.name,
                    "unit_price_minor":p.price_minor.to_string(),
                    "quantity":quantity.to_string(),"subtotal_minor":subtotal.to_string()
                }));
            }
            line_count += size as i64;
            lines.reverse();
            let input = json!({"idempotency_key": format!("cart-{case}-{round}"), "lines": lines});
            let receipt = creates[case]
                .request(&counter, buyer.post_json(&path, input.clone()), 201)
                .await?;
            let id = receipt["id"]
                .as_str()
                .ok_or(Error::Storage)?
                .parse::<Key<Purchase>>()?;
            assert!(ids.insert(id), "duplicate receipt for a distinct cart");
            assert_eq!(receipt["has_image"], false);
            assert_eq!(receipt["organization_id"], f.org.to_string());
            assert_eq!(receipt["currency"], "KRW");
            assert_eq!(receipt["total_minor"], total.to_string());
            assert!(
                receipt["lines"] == Value::Array(expected),
                "incorrect line snapshot"
            );
            orders.push(Order { input, receipt });
            if orders.len() == 1 {
                list_one = list(&counter, &mut buyer, &path, &orders).await?;
            }
        }
    }

    // A replay and a list must return the purchase-time prices even when
    // the catalog has since changed. Keep all setup writes outside timing.
    let mut tx = f.tx(&app).await?;
    for p in &original {
        tx.update(
            &products,
            p.id,
            None,
            vec![Product::PRICE_MINOR.set(p.price_minor + 1)],
        )
        .await?;
    }
    tx.commit().await?;
    for (i, saved) in orders.iter().enumerate() {
        let actual = replays[i % 2]
            .request(&counter, buyer.post_json(&path, saved.input.clone()), 200)
            .await?;
        assert!(
            actual == saved.receipt,
            "replay changed the original receipt"
        );
    }
    let list_full = list(&counter, &mut buyer, &path, &orders).await?;
    assert_eq!(f.counts(&app).await?, (orders.len() as i64, line_count));
    let mut tx = f.tx(&app).await?;
    let current = tx.all(&products).await?;
    assert_eq!(current.len(), PRODUCTS);
    for ((row, before), sold) in current.iter().zip(&original).zip(demand) {
        assert_eq!(row.id, before.id);
        assert_eq!(row.price_minor, before.price_minor + 1);
        assert_eq!(row.stock, STOCK - sold);
    }
    let remaining: i64 = current.iter().map(|p| p.stock).sum();
    assert_eq!(
        remaining,
        STOCK * PRODUCTS as i64 - demand.iter().sum::<i64>()
    );
    tx.commit().await?;
    spending::compare(&counter, engine, &mut buyer, &f, &orders).await?;
    super::phase(|| bulk::compare(&app, &f, engine)).await?;
    app.close().await;

    for ((size, created), replayed) in [1, PRODUCTS].into_iter().zip(creates).zip(replays) {
        created.report(engine, "place", size);
        replayed.report(engine, "replay", size);
    }
    let one = list_one.report(engine, "list", 1);
    let full = list_full.report(engine, "list", orders.len());
    assert!(full > 0 && full <= one, "unexpected order list fetch count");
    Ok(())
}
