// Exercise page 200 on the three real drivers without a timing threshold.
#[cfg(all(feature = "sqlite", feature = "html"))]
mod criteria;
mod cursor;
mod profile;

use nuages::{data::measure_queries, prelude::*};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[derive(Model)]
#[model(name = "catalog.Offer", table = "list_offer")]
#[schema(fields(id, title, enabled, note, memo, memo_public))]
struct Offer {
    id: Key<Self>,
    title: String,
    enabled: bool,
    note: String,
    memo: String,
    memo_public: bool,
    published: bool,
    archived: bool,
}

impl Policy for Offer {
    fn can_admin(actor: &Actor) -> bool {
        actor.can("catalog.review")
    }

    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::PUBLISHED.eq(true)
    }

    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        ACTOR_FIELDS.fetch_add(1, Relaxed);
        let mut fields = FieldAccess::schema();
        fields.hide(Self::NOTE);
        fields
    }

    const FIELD_MASKS: &'static [FieldMask<Self>] = &[Self::MEMO.hide_if(hide_memo)];
}

// The API-only reopen uses the same table, scope and column rule expressed
// as an unrestricted mask. It cannot give the planner a narrower guarantee.
pub(super) enum Masks {
    Columns,
    Flags,
    Full,
}
struct Flags;
impl Policy<Flags> for Offer {
    fn can_admin(actor: &Actor) -> bool {
        actor.can("catalog.review")
    }

    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        <Self as Policy>::scope(actor)
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        <Self as Policy>::fields(actor)
    }
    const FIELD_MASKS: &'static [FieldMask<Self>] = &[Self::MEMO.visible_when(Self::MEMO_PUBLIC)];
}

struct Full;
impl Policy<Full> for Offer {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        <Self as Policy>::scope(actor)
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        <Self as Policy>::fields(actor)
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, actor, access| {
        if hide_memo(row, actor) {
            access.hide(Self::MEMO);
        }
    });
}

static CHECKS: AtomicU64 = AtomicU64::new(0);
static ACTOR_FIELDS: AtomicU64 = AtomicU64::new(0);

fn hide_memo(row: &Offer, _: Option<&Actor>) -> bool {
    CHECKS.fetch_add(1, Relaxed);
    row.id.get() % 8 == 0
}

static RETURNED: AtomicU64 = AtomicU64::new(0);

pub(super) fn observe(rows: u64) {
    RETURNED.fetch_add(rows, Relaxed);
}

pub(super) fn register(app: App, published: bool, masks: Masks) -> App {
    if !published {
        return app.model::<Offer>();
    }
    match masks {
        Masks::Columns => mount::<()>(app),
        Masks::Flags => mount::<Flags>(app),
        Masks::Full => mount::<Full>(app),
    }
}

fn feedback<Site: 'static>() -> Resource<Offer, Site>
where
    Offer: Policy<Site>,
{
    Resource::<Offer, Site>::new()
        .name("catalog.feedback")
        .api("/offer-feedback/")
        .read_only()
        .narrow(|_| Offer::ARCHIVED.eq(false))
        .page_size(20)
        .search(Offer::TITLE)
        .search(Offer::MEMO)
}

fn mount<Site: 'static>(app: App) -> App
where
    Offer: Policy<Site>,
{
    app.mount(
        Resource::<Offer, Site>::new()
            .name("catalog.offers")
            .api("/offers/")
            .read_only()
            .narrow(|_| Offer::ARCHIVED.eq(false))
            .order_by_expr(Offer::TITLE.asc())
            .page_size(20)
            .search(Offer::TITLE)
            .filter_by(Offer::ENABLED),
    )
    .mount(feedback::<Site>())
    .mount(
        Resource::<Offer, Site>::new()
            .name("catalog.preview")
            .api("/offer-preview/")
            .read_only()
            .narrow(|_| Offer::ARCHIVED.eq(false))
            .narrow(|_| Offer::TITLE.lt("prod-0008"))
            .order_by_expr(Offer::TITLE.asc())
            .page_size(5)
            .search(Offer::TITLE)
            .search(Offer::MEMO)
            .sortable(Offer::MEMO)
            .filter_by(Offer::MEMO),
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
            Offer::MEMO.set("review".into()),
            Offer::MEMO_PUBLIC.set((index + 1) % 8 != 0),
        ]
    });
    tx.insert_many(entries.collect()).await?;
    tx.commit().await
}

async fn title_search(app: &Application, rows: u64, calls: u64) -> Result<Value> {
    let mut client = app.client();
    CHECKS.store(0, Relaxed);
    RETURNED.store(0, Relaxed);
    let (reply, stats) = measure_queries(client.get("/offers/?q=prod&page=200")).await;
    let page = reply?.expect_status(200).json()?;
    assert_eq!((stats.statements, stats.rows_returned), (1, rows));
    assert_eq!(RETURNED.swap(0, Relaxed), rows);
    assert_eq!(CHECKS.swap(0, Relaxed), calls);
    Ok(page)
}

pub(super) async fn compare_full_mask(app: &Application, expected: Value) -> Result<()> {
    assert_eq!(title_search(app, 4001, 4001).await?, expected);
    cursor::opaque_mask(app).await
}

// A match is possible only on a conditionally hidden column. Count both
// SQL calls and transferred rows, then compare the complete ordered page.
async fn memo_search(app: &Application, statements: u64, rows: u64, checks: u64) -> Result<Value> {
    let mut client = app.client();
    CHECKS.store(0, Relaxed);
    let (reply, stats) = measure_queries(client.get("/offer-feedback/?q=review&page=200")).await;
    let page = reply?.expect_status(200).json()?;
    assert_eq!((stats.statements, stats.rows_returned), (statements, rows));
    assert_eq!(CHECKS.swap(0, Relaxed), checks);
    let ids = (3..=4802)
        .rev()
        .filter(|id| id % 8 != 0)
        .skip(3980)
        .take(20);
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 20);
    for (row, id) in items.iter().zip(ids) {
        assert_eq!(row["id"], id.to_string());
        assert_eq!(row["memo"], "review");
    }
    assert_eq!(page["has_next"], true);
    Ok(page)
}

pub(super) async fn compare_flags(app: &Application, expected: Value) -> Result<()> {
    assert_eq!(memo_search(app, 1, 21, 0).await?, expected);
    cursor::deep_page(app, &expected).await?;
    // Suppressing the memo does not suppress a separate match on title.
    let mut client = app.client();
    let page = client
        .get("/offer-preview/?q=prod&page=2")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(page["items"][0]["title"], "prod-0007");
    assert!(page["items"][0].get("memo").is_none());
    for query in ["q=review", "memo=review", "sort=memo"] {
        let page = client
            .get(&format!("/offer-preview/?{query}"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(page["items"].as_array().unwrap().len(), 5);
        assert_eq!(page["has_next"], false);
    }
    let mut tx = app.snapshot().await?;
    let mut visible = tx
        .resource_for::<Offer, Flags>("catalog.feedback")?
        .filter_expr(Offer::MEMO.eq("review"));
    let (count, stats) = measure_queries(visible.count()).await;
    assert_eq!(
        (count?, stats.statements, stats.rows_returned),
        (4200, 1, 1)
    );
    assert_eq!(visible.aggregate(|o| o.id.count()).await?, 4200);
    assert_eq!(visible.page(200).await?.into_json(), expected);
    let mut hidden = visible.refine(Offer::TITLE.eq("prod-0007"));
    assert!(!hidden.exists().await?);
    assert!(hidden.first().await?.is_none());
    assert!(matches!(
        visible.values_expr(Offer::MEMO).page(1).await,
        Err(Error::Invalid(_))
    ));
    tx.commit().await
}

pub(super) async fn exercise(app: &Application) -> Result<(Value, Value)> {
    let mut client = app.client();
    let mut tx = app.snapshot().await?;
    let name = "catalog.offers";
    let filter = || Offer::ENABLED.eq(true);
    RETURNED.store(0, Relaxed);
    CHECKS.store(0, Relaxed);
    let mut offers = tx.resource::<Offer>(name)?.filter_expr(filter());
    assert_eq!(offers.count().await?, 4800);
    assert_eq!(RETURNED.swap(0, Relaxed), 1);
    assert!(offers.exists().await?);
    assert_eq!(RETURNED.swap(0, Relaxed), 1);
    assert_eq!(CHECKS.load(Relaxed), 0);
    let via_report = offers.page(200).await?;
    assert_eq!(via_report.page, 200);
    assert_eq!(via_report.previous_number(), Some(199));
    assert_eq!(via_report.next_number(), Some(201));
    assert_eq!(RETURNED.swap(0, Relaxed), 21);
    assert_eq!(CHECKS.load(Relaxed), 20);
    assert!(matches!(
        tx.resource::<Offer>(name)?
            .filter_expr(Offer::NOTE.eq("internal"))
            .count()
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.resource::<Offer>(name)?
            .order_by_expr(Offer::NOTE.desc().nulls_first())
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
    for item in via_report["items"].as_array().unwrap() {
        let id: i64 = item["id"].as_str().unwrap().parse().unwrap();
        assert_eq!(item.get("memo").is_none(), id % 8 == 0);
    }
    assert_eq!(title_search(app, 21, 20).await?, via_report);
    for query in ["enabled=true", "q=prod&enabled=true"] {
        let url = format!("/offers/?page=200&{query}");
        let page = client.get(&url).await?.expect_status(200).json()?;
        assert_eq!(page, via_report);
        assert_eq!(RETURNED.swap(0, Relaxed), 21);
        assert_eq!(CHECKS.swap(0, Relaxed), 20);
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
    affected_columns(app).await?;
    cursor::callbacks(app).await?;
    Ok((via_report, memo_search(app, 2, 4573, 4573).await?))
}

async fn affected_columns(app: &Application) -> Result<()> {
    // The sixth offer's memo is hidden. A title match still qualifies it,
    // but a match on the memo alone must not provide a next-page hint.
    let mut client = app.client();
    let base = "/offer-preview/";
    let first = client.get(base).await?.expect_status(200).json()?;
    assert_eq!(first["has_next"], true);
    for query in ["q=review", "memo=review", "sort=memo"] {
        let page = client
            .get(&format!("{base}?{query}"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(page["items"], first["items"]);
        assert_eq!(page["has_next"], false);
    }
    let mixed = client
        .get("/offer-preview/?q=prod&page=2")
        .await?
        .expect_status(200)
        .json()?;
    let row = &mixed["items"][0];
    assert_eq!(row["title"], "prod-0007");
    assert!(row.get("memo").is_none());
    let id: Key<Offer> = row["id"].as_str().unwrap().parse()?;

    let mut tx = app.snapshot().await?;
    let mut preview = tx.resource::<Offer>("catalog.preview")?;
    let mut last = preview.refine(Offer::TITLE.eq("prod-0007"));
    assert_eq!(last.get(id).await?, *row);
    assert_eq!(last.first().await?.as_ref(), Some(row));
    assert_eq!(
        last.branch().values(|o| o.title).page(1).await?.items,
        ["prod-0007"]
    );
    assert_eq!(last.aggregate(|o| o.id.count()).await?, 1);
    // Excluding a nonmatch must still require visibility of the input.
    let mut excluded = last.branch().exclude(|o| o.memo.eq("different"));
    assert_eq!(excluded.count().await?, 0);
    assert!(matches!(excluded.get(id).await, Err(Error::NotFound)));
    drop(excluded);
    assert!(matches!(
        last.branch()
            .exclude_expr(Offer::NOTE.eq("other"))
            .count()
            .await,
        Err(Error::Forbidden)
    ));
    let restricted = || Offer::MEMO.eq("review");
    {
        let mut hidden = last.refine(restricted());
        assert!(matches!(hidden.get(id).await, Err(Error::NotFound)));
        assert_eq!(hidden.count().await?, 0);
        assert!(!hidden.exists().await?);
        assert!(hidden.first().await?.is_none());
    }
    let ((), stats) = measure_queries(async {
        let mut hidden = last.refine(restricted());
        assert!(matches!(
            hidden.branch().values_expr(Offer::TITLE).page(1).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            hidden.aggregate(|o| o.id.count()).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            last.branch().values_expr(Offer::MEMO).page(1).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            last.branch()
                .group_by(|o| o.memo)
                .annotate(|o| o.id.count())
                .all()
                .await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            last.aggregate(|o| o.memo.count()).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            last.aggregate(|o| o.id.count().filter(o.memo.eq("review")))
                .await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            last.order_by_expr(Offer::MEMO.asc())
                .aggregate(|o| o.id.count())
                .await,
            Err(Error::Invalid(_))
        ));
    })
    .await;
    assert_eq!(stats.statements, 0);
    tx.commit().await
}
