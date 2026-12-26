// Run with compare.py against two clean source archives. Only this consumer
// uses the old/new policy syntax switch. Both framework trees stay intact.
#[path = "../tests/support/isolated.rs"]
mod isolated;

use nuages::{data, prelude::*};
use serde_json::json;
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    time::Instant,
};
use tracing_subscriber::prelude::*;

static ACTOR_FIELDS: AtomicUsize = AtomicUsize::new(0);
static ROW_RULES: AtomicUsize = AtomicUsize::new(0);
static SQL: AtomicUsize = AtomicUsize::new(0);
static TOTAL_SQL: AtomicUsize = AtomicUsize::new(0);
static RETURNED: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
struct RowCounter {
    product: bool,
    rows: u64,
}
impl tracing::field::Visit for RowCounter {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "db.statement" {
            self.product = value.contains("catalog_product");
        }
    }
    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "rows_returned" {
            self.rows = value;
        }
    }
    fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
}

struct Queries;
impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Queries {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            TOTAL_SQL.fetch_add(1, SeqCst);
            let mut counter = RowCounter::default();
            event.record(&mut counter);
            if counter.product {
                SQL.fetch_add(1, SeqCst);
                RETURNED.fetch_add(counter.rows as usize, SeqCst);
            }
        }
    }
}

#[derive(Model)]
#[model(name = "catalog.Product", table = "catalog_product")]
#[schema(fields(id, title, note, amount, enabled, version))]
struct Product {
    id: Key<Self>,
    #[column(max_len = 5)]
    title: String,
    note: Option<String>,
    #[column(min = 0)]
    amount: i64,
    #[column(default = true)]
    enabled: bool,
    version: Revision,
}

struct Catalog<const MASK: bool, const OBSERVER: bool>;
impl<const MASK: bool, const OBSERVER: bool> Policy<Catalog<MASK, OBSERVER>> for Product {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        ACTOR_FIELDS.fetch_add(1, SeqCst);
        FieldAccess::schema()
    }

    #[cfg(before)]
    fn restrict(&self, _: Option<&Actor>, fields: &mut FieldAccess<Self>) {
        if MASK || OBSERVER {
            self.mask::<MASK>(fields);
        }
    }
    #[cfg(not(before))]
    const ROW_ACCESS: Option<RowAccess<Self>> = if MASK || OBSERVER {
        Some(|row, _, fields| row.mask::<MASK>(fields))
    } else {
        None
    };
}

impl Product {
    fn mask<const MASK: bool>(&self, fields: &mut FieldAccess<Self>) {
        ROW_RULES.fetch_add(1, SeqCst);
        if MASK && self.id.get() % 8 == 0 {
            fields.hide(Self::TITLE);
            fields.hide(Self::ENABLED);
        }
    }
}

fn catalog(url: &str) -> App {
    App::new("Catalog")
        .accounts(Accounts::username())
        .database_url(url)
}

// Each ./db test process owns one clean database. Register storage before
// publication so all three policies see the same keys and database defaults.
async fn seed(root: &Path, url: &str) -> Result<()> {
    let project = catalog(url).model::<Product>().project(root)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let rows = (0..4800)
        .map(|_| vec![Product::TITLE.set("prod".into()), Product::AMOUNT.set(3)])
        .collect();
    assert_eq!(tx.insert_many(rows).await?, 4800);
    tx.commit().await?;
    app.close().await;
    Ok(())
}

async fn measure<const MASK: bool, const OBSERVER: bool>(
    root: &Path,
    url: &str,
    mode: &str,
) -> Result<()> {
    let project = catalog(url)
        .mount(
            Resource::<Product, Catalog<MASK, OBSERVER>>::new()
                .name("catalog.products")
                .api("/api/items/")
                .page_size(20)
                .search(Product::TITLE)
                .filter_by(Product::ENABLED),
        )
        .project(root)?;
    let app = project.start().await?;
    let mut anon = app.client();
    for n in [1, 25, 100, 200, 210, 211, 240, 241] {
        for (kind, ext) in [
            ("plain", ""),
            ("search", "&q=prod"),
            ("flag", "&enabled=true"),
        ] {
            let url = format!("/api/items/?page={n}{ext}");
            let limit = if n <= 200 { 8 } else { 1 };
            let mut reply = None;
            for sample in 0..limit {
                ROW_RULES.store(0, SeqCst);
                ACTOR_FIELDS.store(0, SeqCst);
                SQL.store(0, SeqCst);
                TOTAL_SQL.store(0, SeqCst);
                RETURNED.store(0, SeqCst);
                let start = Instant::now();
                let response = anon.get(&url).await?.expect_status(200);
                let ns = start.elapsed().as_nanos();
                let body = response.json()?;
                let row = json!({
                    "mode":mode,"page":n,"kind":kind,"sample":sample,"ns":ns,
                    "actor_fields":ACTOR_FIELDS.load(SeqCst),"row_rules":ROW_RULES.load(SeqCst),
                    "sql":SQL.load(SeqCst),"total_sql":TOTAL_SQL.load(SeqCst),"rows_returned":RETURNED.load(SeqCst)
                });
                if let Some(first) = &reply {
                    assert_eq!(&body, first);
                    println!("sample {row}");
                } else {
                    println!("response {mode} {kind} {n} {body}");
                    reply = Some(body);
                }
            }
        }
    }
    app.close().await;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Queries)).unwrap();
    let url = isolated::database_url()?;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    seed(root, &url).await?;
    measure::<false, false>(root, &url, "static").await?;
    measure::<true, false>(root, &url, "masked").await?;
    measure::<false, true>(root, &url, "observer").await?;
    Ok(())
}
