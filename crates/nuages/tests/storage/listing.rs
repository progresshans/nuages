// Exercise page 200 on the three real drivers without a timing threshold.
#[cfg(all(feature = "sqlite", feature = "html"))]
mod criteria;

use nuages::prelude::*;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Model)]
#[model(name = "catalog.Offer", table = "list_offer")]
#[schema(fields(id, title, enabled, note))]
struct Offer {
    id: Key<Self>,
    title: String,
    enabled: bool,
    note: String,
    published: bool,
    archived: bool,
}

impl Policy for Offer {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::PUBLISHED.eq(true)
    }

    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        fields.hide(Self::NOTE);
        fields
    }
}

static RETURNED: AtomicU64 = AtomicU64::new(0);

pub(super) fn observe(rows: u64) {
    RETURNED.fetch_add(rows, Relaxed);
}

pub(super) fn register(app: App, published: bool) -> App {
    if !published {
        return app.model::<Offer>();
    }
    app.mount(
        Resource::<Offer>::new()
            .name("catalog.offers")
            .api("/offers/")
            .read_only()
            .narrow(|_| Offer::ARCHIVED.eq(false))
            .order_by(Offer::TITLE.asc())
            .page_size(20)
            .search(Offer::TITLE)
            .filter_by(Offer::ENABLED),
    )
}

pub(super) async fn seed(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    // The two earliest matches must be excluded *before* the offset.
    let entries = (0..4802).map(|index| {
        vec![
            Offer::TITLE.set(format!("prod-{index:04}")),
            Offer::ENABLED.set(true),
            Offer::PUBLISHED.set(index != 0),
            Offer::ARCHIVED.set(index == 1),
            Offer::NOTE.set("internal".into()),
        ]
    });
    tx.insert_many(entries.collect()).await?;
    tx.commit().await
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let mut client = app.client();
    let mut tx = app.snapshot().await?;
    let name = "catalog.offers";
    let filter = || Offer::ENABLED.eq(true);
    RETURNED.store(0, Relaxed);
    let mut offers = tx.resource::<Offer>(name)?.filter(filter());
    assert_eq!(offers.count().await?, 4800);
    assert_eq!(RETURNED.swap(0, Relaxed), 1);
    let via_report = offers.page(200).await?;
    assert_eq!(via_report.page, 200);
    assert_eq!(via_report.previous_number(), Some(199));
    assert_eq!(via_report.next_number(), Some(201));
    assert_eq!(RETURNED.swap(0, Relaxed), 21);
    assert!(matches!(
        tx.resource::<Offer>(name)?
            .filter(Offer::NOTE.eq("internal".into()))
            .count()
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.resource::<Offer>(name)?
            .order_by(Offer::NOTE.desc().nulls_first())
            .page(1)
            .await,
        Err(Error::Forbidden)
    ));
    tx.commit().await?;
    assert_eq!(via_report.items[0]["title"], "prod-3982");
    assert_eq!(via_report.items[19]["title"], "prod-4001");
    assert!(via_report.items[0].get("note").is_none());
    assert!(via_report.has_next);
    let via_report = via_report.into_json();
    for query in ["q=prod", "enabled=true", "q=prod&enabled=true"] {
        let url = format!("/offers/?page=200&{query}");
        let page = client.get(&url).await?.expect_status(200).json()?;
        assert_eq!(page, via_report);
        assert_eq!(RETURNED.swap(0, Relaxed), 21);
    }
    let last = client
        .get("/offers/?q=prod&page=240")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(last["items"][19]["title"], "prod-4801");
    assert_eq!(last["has_next"], false);
    assert_eq!(RETURNED.swap(0, Relaxed), 20);
    let empty = client
        .get("/offers/?q=prod&page=241")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(empty, json!({"items":[], "has_next":false,"page":241}));
    assert_eq!(RETURNED.load(Relaxed), 0);
    Ok(())
}
