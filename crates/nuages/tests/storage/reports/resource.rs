//! The same reusable stock predicate before and after publishing an API.
use nuages::{
    data::{assert_queries, measure_queries},
    prelude::*,
};

mod values;

#[derive(Model)]
#[model(name = "stock.Item", table = "stock_item")]
#[schema(fields(id, category, units, reserve, price, note))]
struct Item {
    id: Key<Self>,
    #[column(max_len = 8)]
    category: String,
    units: i64,
    reserve: Option<i64>,
    price: i64,
    note: String,
    live: bool,
}

impl Policy for Item {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::LIVE.eq(true)
    }

    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        fields.hide(Self::PRICE);
        fields.deny_aggregate(Self::NOTE);
        fields
    }
}

const STOCK: ResourceHandle<Item> = ResourceHandle::new("stock.items");
projection! {
    #[projection(read)]
    Labels for Item { id, category }
}

#[derive(FromQuery, Debug, PartialEq)]
#[from_query(Item)]
struct Entry {
    #[from_query(column = category)]
    section: String,
    #[from_query(display)]
    units: String,
    reserve: Option<i64>,
}

#[derive(FromQuery)]
#[from_query(Item)]
struct Hidden {
    #[from_query(column = price)]
    _cost: i64,
}

#[derive(FromQuery)]
#[from_query(Item)]
struct NoteValue {
    #[from_query(column = note)]
    _note: String,
}

async fn visible_page(mut items: impl ReadScope<Item>, number: u32) -> Result<Page<Entry>> {
    let page = assert_queries(1, items.branch().select::<Entry>().page(number)).await?;
    let (result, sql) = measure_queries(items.branch().select::<Hidden>().page(number)).await;
    assert!(matches!(result, Err(Error::Forbidden)));
    assert_eq!(sql.statements, 0);
    let typed = items.branch().entries().stocked().page(number).await?;
    assert_eq!(typed, page);
    let mut range = items.branch().select::<Entry>().offset(number - 1).limit(1);
    let (values, stats) = measure_queries(range.all()).await;
    assert_eq!(values?, page.items);
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    drop(range);
    let hidden = items.select::<Hidden>();
    assert!(matches!(
        assert_queries(0, hidden.limit(1).all()).await,
        Err(Error::Forbidden)
    ));
    Ok(page)
}

async fn lookup(mut items: impl ReadScope<Item>, id: Key<Item>) -> Result<()> {
    let mut branch = items.refine(Item::ID.eq(id));
    let single = branch.one().await?;
    assert_eq!(single, branch.get(id).await?);
    let mut fixed = branch.entries();
    let batch = fixed.get_many(&[id, id]).await?;
    assert_eq!(batch[0], Some(fixed.one().await?));
    assert_eq!(batch[0], batch[1]);
    Ok(())
}

#[queryset(Item)]
impl ItemQueries {
    fn stocked(self) -> Self {
        self.filter(|c| c.units.gt(0))
    }

    fn stocked_in(self, category: &str) -> Self {
        self.stocked().filter(|c| c.category.eq(category))
    }

    fn entries(self) -> Selected<Item, Entry> {
        self.select::<Entry>()
    }

    async fn fewest(self) -> Result<Option<Item>> {
        self.order_by(|i| i.units.asc()).first().await
    }

    #[aggregate]
    async fn total_in(self, category: &str) -> Result<i64> {
        Ok(self
            .stocked_in(category)
            .aggregate(|i| i.units.sum())
            .await?
            .unwrap_or(0))
    }

    #[aggregate]
    async fn total_price(self) -> Result<Option<i64>> {
        self.aggregate(|i| i.price.sum()).await
    }
}

// Do not select a fresh resource here. The caller may have narrowed the
// fields or rows, or already opened an authenticated snapshot.
async fn totals_for(source: impl ReadScope<Item>) -> Result<Vec<(String, (i64, Option<i64>))>> {
    source
        .stocked()
        .group_by(|c| c.category)
        .annotate(|c| (c.id.count(), c.units.sum()))
        .all()
        .await
}

async fn highest_categories(
    source: impl ReadScope<Item>,
    number: u32,
) -> Result<Page<(String, Option<i64>)>> {
    let c = Item::cols();
    let total = c.units.sum();
    source
        .stocked()
        .group_by(|c| c.category)
        .having(c.id.count().gt(1))
        .annotate_expr(total)
        .order_by_expr(total.desc())
        .page(number)
        .await
}

async fn stock_page(source: impl ReadScope<Item>, number: u32) -> Result<Page<(String, i64)>> {
    source
        .filter(|c| c.units.gt(0))
        .values(|c| (c.category, c.units))
        .page(number)
        .await
}

async fn report(view: ListView<Item>) -> Result<Response> {
    values::visible(view.objects()).await?;
    let items = view.objects().stocked();
    assert_eq!(assert_queries(1, items.branch().total_in("A")).await?, 5);
    let page = view.page()?;
    let named = visible_page(items.branch(), page).await?;
    assert_eq!(
        named.items,
        [Entry {
            section: "A".into(),
            units: "3".into(),
            reserve: None
        }]
    );
    assert_eq!((named.page, named.has_next), (2, true));
    assert_eq!(
        stock_page(view.objects(), page).await?.items,
        [("A".into(), 3)]
    );
    assert_eq!(
        items.aggregate(|c| (c.id.count(), c.units.sum())).await?,
        (4, Some(16))
    );
    assert_eq!(
        assert_queries(1, totals_for(view.objects())).await?,
        totals()
    );
    assert_eq!(
        items
            .branch()
            .group_by(|c| c.category)
            .annotate(|c| (c.id.count(), c.units.sum()))
            .page(page)
            .await?
            .items,
        [("B".into(), (2, Some(11)))]
    );
    let totals = assert_queries(1, highest_categories(view.objects(), page)).await?;
    assert_eq!(totals.items, [("A".into(), Some(5))]);
    assert!(!totals.has_next);
    let rows = items.page(page).await?;
    let id = rows.items[0]["id"].as_str().unwrap().parse()?;
    lookup(view.objects().stocked(), id).await?;
    let batch = items.get([id, id]).await?;
    assert_eq!(batch[0].as_ref(), Some(&rows.items[0]));
    assert_eq!(batch[0], batch[1]);
    view.json(rows)
}

pub(crate) fn register(app: App, published: bool) -> App {
    let app = app.model::<Item>();
    if !published {
        return app;
    }
    app.mount(
        STOCK
            .builder()
            .api("/stock/")
            .read_only()
            .order_by_expr(Item::ID.asc())
            .view(Route::list("stock.report", "/stock-summary/", report).public())
            .page_size(1),
    )
    .mount(
        Resource::<Item>::new()
            .name("stock.labels")
            .read_as::<Labels>()
            .narrow(|_| Item::CATEGORY.eq("B"))
            .api("/stock-labels/"),
    )
}

fn totals() -> Vec<(String, (i64, Option<i64>))> {
    vec![("A".into(), (2, Some(5))), ("B".into(), (2, Some(11)))]
}

pub(crate) async fn seed(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let c = Item::cols();
    let mut ids = Vec::new();
    for (category, units, live) in [
        ("A", 2, true),
        ("A", 3, true),
        ("A", 10, false),
        ("B", 0, true),
        ("B", 7, true),
        ("B", 4, true),
    ] {
        let item = tx
            .insert(vec![
                c.category.set(category.into()),
                c.units.set(units),
                c.reserve.set(None),
                c.price.set(99),
                c.note.set("public".into()),
                c.live.set(live),
            ])
            .await?;
        ids.push(item.id);
    }
    // Before mounting the resource, the model entry point sees all
    // matching rows. A pre-existing filter must survive both named calls.
    let all: QuerySet<Item> = Item::stocked_in("A");
    assert_eq!(tx.count(&all).await?, 3);
    let none = Item::filter(|c| c.category.eq("B")).stocked_in("A");
    assert!(!tx.exists(&none).await?);
    let query = Item::query().filter_expr(Item::scope(None)).stocked();
    assert_eq!(
        tx.grouped(
            query.clone().group_by_expr(c.category),
            (c.id.count(), c.units.sum())
        )
        .await?,
        totals()
    );
    tx.commit().await?;
    storage_batches(app, &ids).await?;
    app.scope(view_starters(&ids)).await?;
    app.scope(values::storage(&ids)).await?;
    // Reuse the same annotated selection for all groups and a bounded
    // page. The unlisted ten-unit item must not affect the result.
    let total = c.units.sum();
    let groups = query
        .group_by(|c| c.category)
        .annotate(|c| (c.id.count(), total))
        .having(total.gt(4))
        .order_by_expr(total.desc());
    let all = assert_queries(1, app.scope(groups.all())).await?;
    assert_eq!(
        all,
        [("B".into(), (2, Some(11))), ("A".into(), (2, Some(5)))]
    );
    let first = assert_queries(1, app.scope(groups.page((1, 1)))).await?;
    assert_eq!(first.items, all[..1]);
    assert!(first.has_next);
    // A model starter sees the ten-unit item before the resource is
    // mounted. The authorized version below keeps its live-row scope.
    let top = Item::group_by(|i| (i.category, i.units))
        .order_by(|i| i.units.sum().desc())
        .annotate(|i| i.id.count())
        .top_per(|i| i.category, 1);
    let rows = assert_queries(1, app.scope(top.all())).await?;
    assert_eq!(rows, [(("A".into(), 10), 1), (("B".into(), 7), 1)]);
    Ok(())
}

async fn view_starters(ids: &[Key<Item>]) -> Result<()> {
    // Storage sees the unlisted entry, a scoped extension does not.
    assert_eq!(assert_queries(1, Item::total_in("A")).await?, 15);
    assert_eq!(Item::filter(|i| i.live).total_in("A").await?, 5);
    assert_eq!(Item::total_price().await?, Some(594));
    assert_eq!(Item::fewest().await?.unwrap().id, ids[3]);
    assert_eq!(Item::stocked_in("B").fewest().await?.unwrap().id, ids[5]);
    assert!(Item::stocked_in("missing").fewest().await?.is_none());
    let cards = assert_queries(0, async { Item::entries().stocked_in("B") }).await;
    assert_eq!(cards.count().await?, 2);
    assert_eq!(
        Item::stocked_in("B").entries().get(ids[4]).await?.units,
        "7"
    );
    // The view may omit the primary key and the columns used by a predicate.
    assert_eq!(assert_queries(1, Entry::count()).await?, ids.len() as i64);
    assert!(assert_queries(1, Entry::exists()).await?);
    let first = assert_queries(1, Entry::get(ids[0])).await?;
    assert_eq!(first.units, "2");
    assert_eq!(Entry::first().await?, Some(first));
    let request = [ids[3], ids[3], Key::new(9900)?];
    let (rows, stats) = measure_queries(Entry::get(request)).await;
    let rows = rows?;
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    assert_eq!(rows[0], rows[1]);
    assert_eq!(rows[0].as_ref().unwrap().units, "0");
    assert_eq!(rows[2], None);
    let live = Labels::filter(|i| i.live).stocked().order_by(|i| i.units);
    assert_eq!(live.first().await?.unwrap().id, ids[4]);
    assert!(matches!(live.get(ids[2]).await, Err(Error::NotFound)));
    assert_eq!(Labels::exclude(|i| i.live).one().await?.id, ids[2]);
    assert!(matches!(Labels::one().await, Err(Error::MultipleObjects)));
    assert_eq!(Labels::all().await?.len(), ids.len());
    let page = Labels::page((2, 2)).await?;
    assert!(page.has_next);
    assert_eq!(page.items[0].id, ids[2]);
    Ok(())
}

async fn storage_batches(app: &Application, ids: &[Key<Item>]) -> Result<()> {
    // Non-Clone model and result. The scan order disagrees with the query
    // order, and the fixed output intentionally omits the key.
    let request = [ids[1], ids[2], ids[3], ids[0], ids[1], Key::new(9900)?];
    let source = Item::stocked()
        .filter_expr(Item::scope(None))
        .order_by(|c| c.units.asc());
    let (batch, stats) = measure_queries(app.scope(source.get(&request))).await;
    let units = batch?
        .into_iter()
        .map(|v| v.map(|item| item.units))
        .collect::<Vec<_>>();
    assert_eq!(units, [Some(3), None, None, Some(2), Some(3), None]);
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));
    let fixed = source.select::<Entry>();
    let selected = assert_queries(1, app.scope(fixed.get(request.as_slice()))).await?;
    assert_eq!(selected[0], selected[4]);
    assert_eq!(selected[0].as_ref().unwrap().section, "A");
    assert_eq!(selected[3].as_ref().unwrap().reserve, None);
    let shown = selected
        .into_iter()
        .map(|v| v.map(|row| row.units))
        .collect::<Vec<_>>();
    assert_eq!(
        shown,
        units
            .into_iter()
            .map(|n| n.map(|v| v.to_string()))
            .collect::<Vec<_>>()
    );
    let direct = app.scope(Item::get(request.to_vec())).await?;
    assert_eq!(direct[1].as_ref().unwrap().units, 10);
    assert_eq!(direct[2].as_ref().unwrap().units, 0);
    assert!(direct[5].is_none());
    assert!(
        assert_queries(0, app.scope(fixed.get([])))
            .await?
            .is_empty()
    );
    Ok(())
}

async fn grouped_reads(tx: &mut Transaction) -> Result<()> {
    let c = Item::cols();
    let metrics = (c.id.count(), c.units.sum());
    assert!(matches!(
        tx.grouped(Item::group_by(|c| c.category), metrics).await,
        Err(Error::Forbidden)
    ));
    // The same named entry point cannot grant raw storage access. Bound
    // scopes keep the live-row predicate and reject out-of-schema filters.
    let (raw, stats) = measure_queries(tx.count(&Item::stocked())).await;
    assert!(matches!(raw, Err(Error::Forbidden)));
    assert_eq!(stats.statements, 0);
    assert_eq!(STOCK.read(tx)?.stocked_in("A").count().await?, 2);
    assert_eq!(assert_queries(1, STOCK.read(tx)?.total_in("A")).await?, 5);
    assert_eq!(STOCK.read(tx)?.stocked_in("B").total_in("A").await?, 0);
    assert!(matches!(
        assert_queries(0, STOCK.read(tx)?.total_price()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, tx.resource::<Item>("stock.labels")?.entries().page(1)).await,
        Err(Error::Forbidden)
    ));
    let (groups, stats) = measure_queries(totals_for(STOCK.read(tx)?)).await;
    assert_eq!(groups?, totals());
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));
    let first = assert_queries(1, highest_categories(STOCK.read(tx)?, 1)).await?;
    assert_eq!(first.items, [("B".into(), Some(11))]);
    assert!(first.has_next);
    let top = STOCK
        .read(tx)?
        .stocked()
        .group_by(|c| (c.category, c.units))
        .annotate(|c| c.id.count())
        .order_by_expr(c.units.sum().desc())
        .top_per(|c| c.category, 1);
    let best = assert_queries(1, top.all()).await?;
    assert_eq!(best, [(("A".into(), 3), 1), (("B".into(), 7), 1)]);

    let partition = STOCK
        .read(tx)?
        .group_by(|i| i.category)
        .annotate(|i| i.id.count())
        .top_per(|i| i.price, 1);
    assert!(matches!(
        assert_queries(0, partition.all()).await,
        Err(Error::Forbidden)
    ));
    let sort = STOCK
        .read(tx)?
        .group_by_expr(c.category)
        .annotate_expr(c.id.count())
        .order_by(|i| i.note);
    assert!(matches!(
        assert_queries(0, sort.page(1)).await,
        Err(Error::Forbidden)
    ));

    // A private value can change membership or position even if it is
    // never selected. All branches and conditional metrics are checked.
    let forbidden = STOCK
        .read(tx)?
        .group_by(|c| c.category)
        .annotate(|c| c.id.count())
        .having(c.units.sum().gte(0).or(c.price.sum().gt(100)));
    assert!(matches!(
        assert_queries(0, forbidden.all()).await,
        Err(Error::Forbidden)
    ));
    let denied = STOCK
        .read(tx)?
        .group_by(|c| c.category)
        .order_by_expr(c.id.count().filter(c.note.eq("public")).desc())
        .annotate(|c| c.units.sum());
    assert!(matches!(
        assert_queries(0, denied.page(1)).await,
        Err(Error::Forbidden)
    ));
    let labels = tx
        .resource::<Item>("stock.labels")?
        .group_by(|c| c.category)
        .annotate(|c| c.id.count())
        .having(c.units.sum().is_not_null());
    assert!(matches!(
        assert_queries(0, labels.all()).await,
        Err(Error::Forbidden)
    ));

    Ok(())
}

async fn ordered_reads(tx: &mut Transaction) -> Result<()> {
    let c = Item::cols();
    let metrics = (c.id.count(), c.units.sum());
    // The helper must preserve the caller’s complete order, including ties.
    assert_eq!(
        stock_page(
            STOCK.read(tx)?.order_by_expr((Item::UNITS, Item::ID.asc())),
            1
        )
        .await?
        .items,
        [("B".into(), 7)]
    );
    // Clearing restores the resource's own ordering, without broadening the filter.
    let reset = STOCK
        .read(tx)?
        .stocked()
        .order_by(|i| i.units)
        .clear_ordering();
    assert_eq!(reset.values_expr(c.units).page(1).await?.items, [2]);
    let mut items = STOCK.read(tx)?.stocked();
    let branch = items.refine(c.category.eq("B")).order_by(|c| c.units);
    let last = visible_page(branch, 2).await?;
    assert_eq!(
        last.items,
        [Entry {
            section: "B".into(),
            units: "4".into(),
            reserve: None
        }]
    );
    assert_eq!((last.page, last.has_next), (2, false));
    assert_eq!(
        totals_for(items.refine(c.category.eq("B"))).await?,
        [("B".into(), (2, Some(11)))]
    );
    assert_eq!(items.count().await?, 4);
    assert_eq!(
        items
            .aggregate(|c| (
                c.units.min(),
                c.units.max(),
                c.reserve.sum(),
                c.reserve.count()
            ))
            .await?,
        (Some(2), Some(7), None, 0)
    );
    assert_eq!(
        items
            .aggregate(|c| c.units.sum().filter(c.category.eq("B")))
            .await?,
        Some(11)
    );
    let mut empty = items.refine(c.units.gt(7));
    assert_eq!(empty.aggregate_expr(metrics).await?, (0, None));
    assert!(
        empty
            .group_by_expr(c.category)
            .annotate_expr(metrics)
            .all()
            .await?
            .is_empty()
    );
    let first = items
        .branch()
        .group_by_expr(c.category)
        .annotate_expr(metrics)
        .page(1)
        .await?;
    let second = items
        .branch()
        .group_by_expr(c.category)
        .annotate_expr(metrics)
        .page(2)
        .await?;
    assert!(first.has_next && !second.has_next);
    assert_eq!([first.items, second.items].concat(), totals());
    let page = items
        .branch()
        .values(|i| (i.category, i.units, i.reserve))
        .page(1)
        .await?;
    assert_eq!(page.items, [("A".into(), 2, None)]);
    let mut values = vec![];
    let mut ids = vec![];
    let n = items
        .stream((c.id, c.units), |(id, units)| {
            ids.push(id);
            values.push(units);
            std::future::ready(Ok(()))
        })
        .await?;
    assert_eq!(n, 4);
    assert_eq!(values, [2, 3, 7, 4]);

    // Carry the visible tie-breaker through a narrowed SQL projection.
    // The first two values of the primary sort column are identical.
    let key = CursorKey::generate()?;
    let mut sorted = items.branch().order_by_expr(c.category.asc());
    let first = ReadScope::cursor_page(&mut sorted, &key, None).await?;
    assert_eq!(first.items[0]["id"], ids[0].to_string());
    assert!(first.items[0].get("price").is_none());
    let next = sorted.cursor_page(&key, first.next.as_deref()).await?;
    assert_eq!(next.items[0]["id"], ids[1].to_string());

    // The mount's page size is one. Four independent IDs still use one
    // statement, and duplicates do not inflate reads or lose their slots.
    let (empty, stats) = measure_queries(items.get_many(&[])).await;
    assert!(empty?.is_empty());
    assert_eq!(stats.statements, 0);
    let request = [ids[3], ids[0], ids[2], ids[1], ids[3], Key::new(9900)?];
    let (batch, stats) = measure_queries(items.get_many(&request)).await;
    let batch = batch?;
    assert_eq!((stats.statements, stats.rows_returned), (1, 4));
    assert_eq!(batch.len(), request.len());
    lookup(items.branch(), ids[0]).await?;
    let mut fixed = items.branch().select::<Entry>();
    let (typed, stats) = measure_queries(fixed.get_many(&request)).await;
    assert_eq!((stats.statements, stats.rows_returned), (1, 4));
    let typed = typed?;
    assert_eq!(typed.len(), request.len());
    for (entry, json) in typed.iter().zip(&batch) {
        assert_eq!(
            entry.as_ref().map(|row| row.units.as_str()),
            json.as_ref().map(|row| row["units"].as_str().unwrap())
        );
    }
    assert!(matches!(fixed.one().await, Err(Error::MultipleObjects)));
    drop(fixed);
    let (serial, stats) = measure_queries(async {
        for (&id, row) in request.iter().zip(&batch) {
            match items.get(id).await {
                Ok(item) => assert_eq!(row.as_ref(), Some(&item)),
                Err(Error::NotFound) => assert!(row.is_none()),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    })
    .await;
    serial?;
    assert_eq!((stats.statements, stats.rows_returned), (6, 5));
    let mut filtered = items.refine(c.units.gt(4));
    let (narrow, stats) = measure_queries(filtered.get_many(&request)).await;
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    assert_eq!(narrow?, [None, None, batch[2].clone(), None, None, None]);

    // The same ID on both sides of a batch boundary is still read once.
    let mut many = vec![ids[0]];
    many.extend(
        (1000..3000)
            .map(Key::<Item>::new)
            .collect::<Result<Vec<_>>>()?,
    );
    many.push(ids[0]);
    let (wide, stats) = measure_queries(items.get_many(&many)).await;
    let wide = wide?;
    assert!((2..=4).contains(&stats.statements));
    assert_eq!(stats.rows_returned, 1);
    assert_eq!(wide[0], batch[1]);
    assert_eq!(wide[0], wide[2001]);
    assert!(wide[1..2001].iter().all(Option::is_none));
    let (values, stats) =
        measure_queries(items.branch().values(|i| (i.id, i.units)).get(&many)).await;
    let values = values?;
    assert!((2..=4).contains(&stats.statements));
    assert_eq!(stats.rows_returned, 1);
    assert_eq!(values[0], Some((ids[0], 2)));
    assert_eq!(values[0], values[2001]);
    assert!(values[1..2001].iter().all(Option::is_none));
    let (wide, stats) = measure_queries(items.select::<Entry>().get_many(&many)).await;
    let wide = wide?;
    assert!((2..=4).contains(&stats.statements));
    assert_eq!(stats.rows_returned, 1);
    assert_eq!(wide[0], typed[1]);
    assert_eq!(wide[0], wide[2001]);
    assert!(wide[1..2001].iter().all(Option::is_none));

    Ok(())
}

async fn restricted_reads(tx: &mut Transaction) -> Result<()> {
    let c = Item::cols();
    let metrics = (c.id.count(), c.units.sum());
    // A safe column cannot launder a hidden condition, CASE dependency,
    // omitted schema field or actor-hidden grouping key.
    let (result, stats) = measure_queries(async {
        let mut items = STOCK.read(tx)?.stocked();
        {
            let mut hidden = items.branch().select::<Hidden>();
            assert!(matches!(hidden.count().await, Err(Error::Forbidden)));
            assert!(matches!(hidden.exists().await, Err(Error::Forbidden)));
        }
        {
            let mut denied = items.branch().select::<NoteValue>();
            assert!(matches!(denied.count().await, Err(Error::Forbidden)));
            assert!(matches!(denied.exists().await, Err(Error::Forbidden)));
        }
        assert!(matches!(
            items.branch().select::<Hidden>().get_many(&[]).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            items
                .branch()
                .group_by_expr(c.price)
                .annotate_expr(metrics)
                .all()
                .await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            items.aggregate(|c| c.price.sum()).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            items.branch().values_expr((c.units, c.price)).page(1).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            items
                .aggregate(|c| c.id.count().filter(c.price.gt(0)))
                .await,
            Err(Error::Forbidden)
        ));
        // The hidden value only appears in a later function argument.
        db_function! { Unless(i64, i64) -> Option<i64> { sql_name = "nullif" } }
        db_aggregate! { FirstNote(String) -> Option<String> { sql_name = "min" } }
        assert!(matches!(
            items
                .aggregate(|c| Unless::call(c.units, c.price).count())
                .await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            items.aggregate(|c| FirstNote::call(c.note)).await,
            Err(Error::Forbidden)
        ));
        let conditional = ValueExpr::when(c.price.gt(0), c.units.expr(), ValueExpr::literal(0));
        assert!(matches!(
            items.aggregate_expr(conditional.sum()).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            items.aggregate(|c| c.live.count()).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            items
                .branch()
                .group_by_expr(c.note)
                .annotate_expr(metrics)
                .all()
                .await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            items.aggregate(|c| c.note.count()).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            items
                .aggregate(|c| c.id.count().filter(c.note.eq("public")))
                .await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            totals_for(tx.resource::<Item>("stock.labels")?).await,
            Err(Error::Forbidden)
        ));
        let mut labels = tx.resource::<Item>("stock.labels")?;
        assert!(matches!(
            labels.branch().select::<Entry>().page(1).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            labels
                .branch()
                .group_by_expr(c.category)
                .annotate_expr(metrics)
                .all()
                .await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            labels.stream(c.units, |_| std::future::ready(Ok(()))).await,
            Err(Error::Forbidden)
        ));
        Ok::<_, Error>(())
    })
    .await;
    result?;
    assert_eq!(stats.statements, 0);
    let labels = tx
        .resource::<Item>("stock.labels")?
        .select::<Labels>()
        .page(1)
        .await?;
    assert_eq!(labels.items.len(), 3);
    assert!(
        labels
            .items
            .iter()
            .all(|label| label.category == "B" && label.id.get() > 0)
    );
    assert_eq!(
        tx.resource::<Item>("stock.labels")?
            .group_by(|i| i.category)
            .annotate(|i| i.id.count())
            .all()
            .await?,
        [("B".into(), 3)]
    );
    assert_eq!(
        STOCK.read(tx)?.values_expr(c.note).page(1).await?.items,
        ["public"]
    );
    Ok(())
}

// Keep the same read view for all three checks. Each phase owns only
// its own query futures and returns before the HTTP report starts.
pub(crate) async fn exercise(app: &Application) -> Result<()> {
    // A mounted model cannot recover storage access through an empty batch.
    assert!(matches!(
        assert_queries(0, app.scope(Entry::get_many(&[]))).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, app.scope(Labels::filter(|i| i.live).stocked().all())).await,
        Err(Error::Forbidden)
    ));
    let mut tx = app.snapshot().await?;
    values::visible(STOCK.read(&mut tx)?).await?;
    values::restricted(app, &mut tx).await?;
    grouped_reads(&mut tx).await?;
    ordered_reads(&mut tx).await?;
    restricted_reads(&mut tx).await?;
    tx.commit().await?;

    let http = app
        .client()
        .get("/stock-summary/?page=2")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(http["items"][0]["category"], "A");
    assert_eq!(http["items"][0]["units"], "3");
    assert!(http["items"][0].get("price").is_none());
    Ok(())
}
