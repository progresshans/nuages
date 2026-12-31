mod columns;
mod first;
#[cfg(feature = "sqlite")]
mod generated;
mod independent;
mod leaf;
mod measurement;
mod ordering;
mod responses;

use nuages::prelude::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

// Only the inventory fixture has rows. Count policy work independently of SQL.
static ROW_CHECKS: AtomicUsize = AtomicUsize::new(0);

#[derive(Model)]
#[model(name = "catalog.Item", table = "catalog_item")]
#[schema(fields(id, title, stock, target, listed))]
struct Item {
    id: Key<Self>,
    title: String,
    stock: i64,
    target: i64,
    listed: bool,
}

impl Policy for Item {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(Actor::is_staff) {
            Filter::all()
        } else {
            Self::LISTED.eq(true)
        }
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, mask| {
        ROW_CHECKS.fetch_add(1, Ordering::Relaxed);
        if row.title == "Private stock" {
            mask.hide(Self::STOCK);
            mask.hide(Self::ID);
        }
    });
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
}

schema!(Card for Item, fields(id, title), read_only);

#[derive(FromQuery)]
#[from_query(Item)]
struct StockValue {
    #[from_query(column = stock)]
    _units: i64,
}

async fn stock_total(mut items: impl ReadScope<Item>) -> Result<Option<i64>> {
    items.aggregate(|i| i.stock.sum()).await
}

// Both concrete sources must keep ordering inputs and visibility checks
// when the report branches, looks up a key, or batches positional scans.
async fn masked_page(
    mut selection: impl ReadScope<Item>,
    number: u32,
) -> Result<Page<serde_json::Value>> {
    // A fixed Rust result cannot represent row-by-row missing values.
    let mut fixed = selection.branch().select::<StockValue>();
    assert!(matches!(fixed.page(number).await, Err(Error::Invalid(_))));
    assert!(matches!(fixed.first().await, Err(Error::Invalid(_))));
    assert!(matches!(fixed.count().await, Err(Error::Invalid(_))));
    assert!(matches!(fixed.exists().await, Err(Error::Invalid(_))));
    assert!(matches!(
        fixed.get_many(&[Key::new(1)?]).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        fixed.cursor_page(&CursorKey::new([3; 32]), None).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(fixed.limit(0).await, Err(Error::Invalid(_))));
    assert_eq!(selection.count().await?, 1);
    assert!(selection.exists().await?);
    assert_eq!(selection.first().await?.unwrap()["title"], "In store");
    assert_eq!(selection.one().await?["title"], "In store");
    let page = selection.page(number).await?;
    // A hidden sort input may remove the first physical match. Offsets
    // count visible rows in both the request and transaction entry points.
    let rows = selection
        .branch()
        .offset(7)
        .limit(2)
        .limit(1)
        .offset(0)
        .await?;
    assert_eq!(rows, page.items);
    assert!(
        selection
            .branch()
            .offset(1)
            .limit(1)
            .all()
            .await?
            .is_empty()
    );
    let item = &page.items[0];
    let id: Key<Item> = item["id"].as_str().unwrap().parse()?;
    {
        let mut unavailable = selection.refine(Item::TITLE.eq("Private stock"));
        assert!(!unavailable.exists().await?);
        assert!(unavailable.first().await?.is_none());
        assert!(matches!(unavailable.one().await, Err(Error::NotFound)));
        assert_eq!(unavailable.count().await?, 0);
        assert!(matches!(unavailable.get(id).await, Err(Error::NotFound)));
        assert_eq!(unavailable.get([id]).await?, [None]);
    }
    assert_eq!(selection.get(id).await?, *item);
    let rows = selection
        .get_many(&[id, Key::new(2)?, Key::new(3)?, id])
        .await?;
    assert_eq!(rows, [Some(item.clone()), None, None, Some(item.clone())]);
    Ok(page)
}

async fn stock_view(view: ListView<Item>) -> Result<Response> {
    let selection = view
        .objects()
        .filter(|i| i.listed)
        .order_by(|i| (i.stock.asc(), i.title));
    // A SQL aggregate or typed projection must not skip the dynamic mask.
    assert!(matches!(
        stock_total(selection.branch()).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        selection
            .branch()
            .group_by(|i| i.stock)
            .annotate(|i| i.id.count())
            .all()
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        selection.branch().values_expr(Item::STOCK).page(1).await,
        Err(Error::Invalid(_))
    ));
    let page = masked_page(selection, view.page()?).await?;
    assert!(view.page_url(0, "stock", &[], &[]).is_err());
    assert!(
        view.page_links(&page, "stock", &[], &[("page", "3")])
            .is_err()
    );
    view.json(page)
}

async fn typed_reads(tx: &mut Transaction, ids: &[Key<Item>]) -> Result<()> {
    let item = Item::cols();
    let old = Item::query()
        .filter_expr(Item::LISTED.eq(true) & Item::STOCK.gt(0))
        .order_by_expr((Item::STOCK.asc(), Item::ID.desc()));
    let named = Item::query()
        .filter_expr(item.listed & item.stock.gt(0))
        .order_by_expr((item.stock.asc(), item.id.desc()));
    let minimum = 0;
    let short =
        Item::filter(|i| i.listed & i.stock.gt(minimum)).order_by(|i| (i.stock.asc(), i.id));
    let preview = tx.preview_all(&old)?;
    assert_eq!(preview, tx.preview_all(&named)?);
    assert_eq!(preview, tx.preview_all(&short)?);
    for query in [old, named, short.clone()] {
        assert_eq!(tx.keys(&query).await?, [ids[1], ids[0]]);
    }
    let reset = short.clone().clear_ordering();
    assert_eq!(tx.keys(&reset).await?, [ids[0], ids[1]]);
    let ordered = short.order_by_expr(item.id.asc());
    assert_eq!(tx.keys(&ordered).await?, [ids[0], ids[1]]);

    // Combining a closure with an existing predicate must preserve that predicate.
    let name = String::from("In store");
    let only = ordered.filter(|i| i.title.eq(name) | !i.listed);
    assert_eq!(tx.keys(&only).await?, [ids[0]]);
    assert_eq!(tx.count(&Item::query().filter_expr(item.listed)).await?, 2);
    assert_eq!(tx.count(&Item::filter(|i| !i.listed)).await?, 1);
    assert_eq!(
        tx.count(&Item::filter(|i| i.stock.gt(0) & i.listed))
            .await?,
        2
    );
    assert_eq!(
        tx.count(&Item::filter(|i| i.listed | i.stock.gt(0)))
            .await?,
        3
    );
    Ok(())
}

#[tokio::test]
async fn an_existing_report_can_move_to_a_named_projection_without_changing_storage() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let project = || App::new("Inventory").model::<Item>();
    let initial = project().project(dir.path())?;
    assert!(initial.has_direct_access::<Item>());
    let old = initial.access_plan();
    assert!(old[Item::NAME].direct);
    assert!(old[Item::NAME].reports.is_empty());
    initial.migrations().make()?;
    initial.migration_command("apply").await?;
    let app = initial.start().await?;
    let all = QuerySet::<Item>::new(Filter::all());
    let mut tx = app.transaction().await?;
    let mut ids = Vec::new();
    for (title, listed) in [
        ("In store", true),
        ("Private stock", true),
        ("Unlisted", false),
    ] {
        ids.push(
            tx.insert(vec![
                Item::TITLE.set(title.into()),
                Item::STOCK.set(1),
                Item::TARGET.set(2),
                Item::LISTED.set(listed),
            ])
            .await?
            .id,
        );
    }
    assert_eq!(tx.count(&all).await?, 3);
    typed_reads(&mut tx, &ids).await?;
    tx.commit().await?;
    app.close().await;

    let mounted = project()
        .mount(
            Resource::<Item>::new()
                .name("catalog.items")
                .read_only()
                .api("/items/")
                .view(Route::list("stock", "/by-stock/", stock_view).public())
                .page_size(1),
        )
        .mount(
            Resource::<Item>::new()
                .name("catalog.cards")
                .read_as::<Card>()
                .narrow(|_| Item::TITLE.eq("In store"))
                .api("/cards/"),
        )
        .mount(
            Resource::<Item>::new()
                .name("catalog.nonlocal")
                .read_only()
                .narrow(|_| !Item::query().subquery::<Item>().exists())
                .api("/nonlocal/"),
        )
        .mount(
            Resource::<Item>::new()
                .name("catalog.ranked")
                .read_only()
                .api("/ranked/")
                .order_by(|i| (i.target, i.stock.asc()))
                .sortable(Item::STOCK)
                .sortable(Item::TITLE)
                .page_size(1),
        )
        .project(dir.path())?;
    assert!(!mounted.has_direct_access::<Item>());
    let access = mounted.access_plan();
    assert!(access[Item::NAME].mounted);
    assert!(!access[Item::NAME].direct);
    assert!(!access[Item::NAME].audit_required);
    assert_eq!(
        access[Item::NAME].reports,
        [
            "catalog.cards",
            "catalog.items",
            "catalog.nonlocal",
            "catalog.ranked"
        ]
    );
    assert!(mounted.migrations().make()?.is_none());
    let app = mounted.start().await?;
    let visible = app
        .client()
        .get("/items/")
        .await?
        .expect_status(200)
        .json()?;
    let viewed = app
        .client()
        .get("/by-stock/")
        .await?
        .expect_status(200)
        .json()?;
    // Stock is a secondary default sort term. It must not admit a hidden
    // row to lookahead, even when every stock value happens to be tied.
    let mut client = app.client();
    for path in ["/ranked/", "/ranked/?sort=stock"] {
        assert_eq!(client.get(path).await?.expect_status(200).json()?, viewed);
    }
    let by_title = client
        .get("/ranked/?sort=-title")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(by_title["items"][0]["title"], "Private stock");
    assert!(by_title["items"][0].get("stock").is_none());
    let mut tx = app.snapshot().await?;
    let mut ranked = tx.resource::<Item>("catalog.ranked")?;
    assert_eq!(ranked.page(1).await?.into_json(), viewed);
    assert_eq!(ranked.count().await?, 1);
    let mut replaced = ranked.branch().order_by(|i| i.title);
    assert_eq!(replaced.page(1).await?.into_json(), by_title);
    assert_eq!(replaced.count().await?, 2);
    assert_eq!(replaced.clear_ordering().count().await?, 1);
    assert!(matches!(tx.count(&all).await, Err(Error::Forbidden)));
    assert!(matches!(
        tx.resource::<Item>("missing"),
        Err(Error::NotFound)
    ));
    let items = "catalog.items";
    assert!(matches!(
        tx.resource::<Item>("catalog.nonlocal")?.count().await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.resource::<Item>(items)?
            .filter_expr(Item::query().subquery::<Item>().exists())
            .count()
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.all(&Item::filter(|i| i.listed)).await,
        Err(Error::Forbidden)
    ));
    assert_eq!(tx.resource::<Item>(items)?.count().await?, 2);
    assert_eq!(
        tx.resource::<Item>(items)?.page(1).await?.into_json(),
        visible
    );
    assert!(visible["items"][0].get("stock").is_none());
    // A title-only row in a list cannot identify itself in a positional batch.
    assert!(visible["items"][0].get("id").is_none());
    let rows = tx
        .resource::<Item>(items)?
        .get_many(&[ids[1], ids[0], ids[2]])
        .await?;
    assert!(rows[0].is_none() && rows[2].is_none());
    assert_eq!(rows[1].as_ref(), Some(&viewed["items"][0]));
    // A caller-supplied key should match the same records in a positional
    // batch, an explicit filter, and a single-key resource query.
    let filtered = tx
        .resource::<Item>(items)?
        .filter_expr(Item::ID.eq(ids[1]))
        .first()
        .await?;
    assert_eq!(filtered, rows[0]);
    assert!(matches!(
        tx.resource::<Item>(items)?.get(ids[1]).await,
        Err(Error::NotFound)
    ));
    app.client()
        .get(&format!("/items/{}/", ids[1]))
        .await?
        .expect_status(404);
    // A hidden output field is omitted, while a hidden predicate or
    // ordering input excludes that row from matching in the first place.
    let (first, stats) = nuages::data::measure_queries(tx.resource::<Item>(items)?.first()).await;
    assert_eq!(first?, Some(visible["items"][0].clone()));
    assert_eq!((stats.fetches, stats.rows_returned), (1, 1));
    assert!(matches!(
        tx.resource::<Item>(items)?.get(ids[2]).await,
        Err(Error::NotFound)
    ));
    // With no row-dependent sort input SQL can skip the first row.
    let (plain, stats) =
        nuages::data::measure_queries(tx.resource::<Item>(items)?.limit(1).offset(1).all()).await;
    assert_eq!(plain?, [viewed["items"][0].clone()]);
    assert_eq!((stats.fetches, stats.rows_returned), (1, 1));

    // The title is an explicit input to an arbitrary Rust policy. Both
    // candidates must be checked to skip the first visible row. Masked
    // output columns are omitted from the second one.
    let mut range = tx
        .resource::<Item>(items)?
        .order_by_expr(Item::TITLE.asc())
        .limit(1)
        .offset(1);
    let (selected, stats) = nuages::data::measure_queries(range.all()).await;
    let selected = selected?;
    assert_eq!((stats.fetches, stats.rows_returned), (1, 2));
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["title"], "Private stock");
    assert!(selected[0].get("id").is_none() && selected[0].get("stock").is_none());
    assert_eq!(selected, range.all().await?);
    drop(range);
    let (empty, stats) = nuages::data::measure_queries(async {
        assert!(matches!(
            tx.resource::<Item>(items)?.limit(2).all().await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            tx.resource::<Item>(items)?.offset(0).all().await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            tx.resource::<Item>(items)?
                .in_organization(7)
                .limit(0)
                .all()
                .await,
            Err(Error::Forbidden)
        ));
        tx.resource::<Item>(items)?
            .limit(0)
            .offset(u32::MAX)
            .all()
            .await
    })
    .await;
    assert!(empty?.is_empty());
    assert_eq!(stats.statements, 0);
    let low = || Item::STOCK.compare_column(Compare::Lt, Item::TARGET);
    assert_eq!(
        tx.resource::<Item>(items)?
            .filter_expr(low())
            .count()
            .await?,
        1
    );
    let first = tx
        .resource::<Item>(items)?
        .filter_expr(low())
        .page(1)
        .await?;
    assert_eq!(first.items[0]["id"], json!(ids[0]));
    assert!(!first.has_next);
    assert!(matches!(
        tx.resource::<Item>(items)?
            .filter_expr(low())
            .get(ids[1])
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        tx.resource::<Item>(items)?.in_organization(7).count().await,
        Err(Error::Forbidden)
    ));
    // A match at the beginning must not scan the remaining masked rows
    // in search of a second match for pagination.
    ROW_CHECKS.store(0, Ordering::Relaxed);
    assert!(
        tx.resource::<Item>(items)?
            .order_by_expr((Item::STOCK.asc(), Item::TITLE.asc()))
            .exists()
            .await?
    );
    assert_eq!(ROW_CHECKS.load(Ordering::Relaxed), 1);
    let mut ordered = tx
        .resource::<Item>(items)?
        .filter(|i| i.stock.gt(0))
        .order_by(|i| (i.stock.asc(), i.title));
    assert_eq!(masked_page(ordered.branch(), 1).await?.into_json(), viewed);
    assert_eq!(ordered.count().await?, 1);
    ROW_CHECKS.store(0, Ordering::Relaxed);
    assert!(ordered.exists().await?);
    // Now the first matching row hides stock, so the second is required.
    assert_eq!(ROW_CHECKS.load(Ordering::Relaxed), 2);
    ROW_CHECKS.store(0, Ordering::Relaxed);
    assert_eq!(ordered.first().await?, Some(viewed["items"][0].clone()));
    assert_eq!(ROW_CHECKS.load(Ordering::Relaxed), 2);
    let mut branch = ordered.refine(Item::TITLE.eq("Private stock"));
    assert!(!branch.exists().await?);
    assert!(branch.first().await?.is_none());
    assert_eq!(branch.count().await?, 0);
    assert!(branch.page(1).await?.items.is_empty());
    assert!(matches!(branch.get(ids[1]).await, Err(Error::NotFound)));
    assert_eq!(ordered.get(ids[0]).await?, viewed["items"][0]);
    assert!(ordered.page(2).await?.items.is_empty());
    assert!(matches!(
        tx.resource::<Item>(items)?
            .order_by_expr((Item::ID.asc(), Item::TITLE.desc()))
            .page(1)
            .await,
        Err(Error::Invalid(_))
    ));
    let cards = "catalog.cards";
    assert!(matches!(
        tx.resource::<Item>(cards)?
            .filter(|i| i.listed)
            .count()
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.resource::<Item>(cards)?
            .order_by_expr(Item::STOCK.asc())
            .exists()
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.resource::<Item>(cards)?
            .order_by_expr(Item::STOCK.asc())
            .first()
            .await,
        Err(Error::Forbidden)
    ));
    assert_eq!(tx.resource::<Item>(cards)?.count().await?, 1);
    assert_eq!(
        tx.resource::<Item>(cards)?.get(ids[0]).await?,
        json!({"id":ids[0], "title":"In store"})
    );
    // An expression must consult all inputs, even when the column is
    // inside a condition and only a literal is returned to the caller.
    let replenishment = ValueExpr::when(
        (Item::STOCK.expr() + 1).compare_expr(Compare::Lte, Item::TARGET),
        ValueExpr::literal(1_i64),
        ValueExpr::literal(0_i64),
    )
    .eq(1);
    assert_eq!(
        tx.resource::<Item>(items)?
            .filter_expr(replenishment.clone())
            .count()
            .await?,
        1
    );
    assert!(matches!(
        tx.resource::<Item>(cards)?
            .filter_expr(replenishment)
            .exists()
            .await,
        Err(Error::Forbidden)
    ));
    // A hidden column on either side of a comparison may not be inferred from counts.
    assert!(matches!(
        tx.resource::<Item>(cards)?
            .filter_expr(!low())
            .count()
            .await,
        Err(Error::Forbidden)
    ));
    tx.commit().await?;
    app.close().await;
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn admin_only_reports_do_not_grant_anonymous_access() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = App::new("Inventory")
        .accounts(Accounts::username())
        .commands()
        .mount(
            Resource::<Item>::new()
                .read_only()
                .admin(Admin::at("/stock/").column(Item::TITLE)),
        )
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.snapshot().await?;
    assert!(matches!(
        tx.resource::<Item>(Item::NAME)?.count().await,
        Err(Error::Forbidden)
    ));
    tx.commit().await?;
    let user = app
        .auth()?
        .create_user("reader", &UuidKey::<()>::new_v4()?.to_string())
        .await?;
    let id = user.key_for::<User>().unwrap();
    let mut cmd = app.command(id).await?;
    assert!(matches!(
        cmd.resource::<Item>(Item::NAME)?.count().await,
        Err(Error::Forbidden)
    ));
    cmd.rollback().await?;
    app.auth()?.set_staff(user.id, true).await?;
    let mut cmd = app.command(id).await?;
    assert_eq!(cmd.resource::<Item>(Item::NAME)?.count().await?, 0);
    let mut labels = cmd.resource::<Item>(Item::NAME)?;
    let (result, stats) = nuages::data::measure_queries(labels.get(Key::new(1)?)).await;
    assert!(matches!(result, Err(Error::Forbidden)));
    assert_eq!(stats.statements, 0);
    assert!(matches!(
        cmd.resource::<Item>(Item::NAME)?
            .get_many(&[Key::new(1)?])
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        cmd.resource::<Item>(Item::NAME)?
            .order_by_expr(Item::TARGET.asc())
            .page(1)
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        cmd.resource::<Item>(Item::NAME)?
            .filter_expr(Item::TARGET.lt(3))
            .page(1)
            .await,
        Err(Error::Forbidden)
    ));
    cmd.commit().await?;
    app.close().await;
    Ok(())
}

#[test]
fn access_inspection_names_changes_required_for_a_protected_child() -> Result<()> {
    #[derive(Model)]
    #[model(name="catalog.Line",table="access_line",audit=Required)]
    struct Line {
        id: Key<Self>,
        #[column(on_delete=Cascade)]
        item: Ref<Item>,
        #[column(on_delete=SetNull)]
        alternative: Option<Ref<Item>>,
    }
    let root = tempfile::tempdir()?;
    let app = || App::new("Access").model::<Item>().model::<Line>();
    let issues = app().diagnostics(root.path());
    let errors = issues
        .iter()
        .filter(|c| c.code() == "nuages.model.restrict_delete" && c.is_error())
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), 2);
    let report = serde_json::to_string(&errors)?;
    assert!(
        report.contains("catalog.Line.item") && report.contains("catalog.Line.alternative"),
        "{report}"
    );
    assert!(!report.contains(&root.path().display().to_string()));
    assert!(
        matches!(app().project(root.path()), Err(Error::Schema(ref reason)) if reason.contains("Restrict"))
    );
    assert!(std::fs::read_dir(root.path())?.next().is_none());
    Ok(())
}
