use super::manager;
use nuages::prelude::*;

pub(super) mod movements;

pub(super) const STOCK: ResourceHandle<Product> = ResourceHandle::new("inventory.items");

// Treat surrounding whitespace from a scanner or paste as input noise.
// Case and internal punctuation remain part of the shop's identifier.
#[derive(ModelField, serde::Serialize, serde::Deserialize)]
#[model_field(trim, validate = Sku::validate)]
pub(super) struct Sku(String);

impl Sku {
    fn validate(value: &str) -> std::result::Result<(), &'static str> {
        if value.is_empty() || value.chars().any(char::is_control) {
            Err("invalid_sku")
        } else {
            Ok(())
        }
    }
}

#[derive(Model)]
#[model(name = "supply.Product", table = "supply_product", audit = Required)]
#[schema(fields(id, name, sku(create_only), on_hand, reorder_at, version))]
pub(super) struct Product {
    #[column(label = "상품 ID")]
    id: Key<Self>,
    #[column(label = "상품명", max_len = 120)]
    name: String,
    #[column(label = "품번", unique, max_len = 40)]
    sku: Sku,
    #[column(label = "현재 수량", min = 0)]
    on_hand: i64,
    #[column(label = "발주 기준 수량", min = 0)]
    reorder_at: i64,
    version: Revision,
}

pub(super) fn inventory_reader(actor: &Actor) -> bool {
    manager(actor) || actor.can_model::<Product>(Permission::View)
}

pub(super) fn inventory_editor(actor: &Actor) -> bool {
    manager(actor) || actor.can_model::<Product>(Permission::Change)
}

impl Policy for Product {
    // Keep the public projection while allowing granular back-office grants.
    const STAFF_PERMISSIONS: bool = true;

    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }

    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(inventory_reader) {
            fields.hide(Self::ON_HAND);
            fields.hide(Self::REORDER_AT);
        } else if !actor.is_some_and(manager) {
            // New products need an opening threshold. Only a manager
            // may revise it after the stock record has been created.
            fields.deny_update(Self::REORDER_AT);
        }
        fields
    }

    fn can_create(actor: &Actor) -> bool {
        manager(actor) || actor.can_model::<Product>(Permission::Add)
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        match action {
            Action::Edit => inventory_editor(actor),
            Action::Delete => actor.can_model::<Product>(Permission::Delete),
            Action::Named(_) => false,
        }
    }

    fn can_admin(actor: &Actor) -> bool {
        inventory_reader(actor)
    }

    fn can_view_history(&self, actor: &Actor) -> bool {
        inventory_reader(actor)
    }
}

schema!(ProductName for Product, fields(id, name), read_only);
schema!(ProductCard for Product, fields(id, sku, name), read_only);

pub(super) fn names() -> Resource<Product> {
    Resource::new()
        .name("catalog.names")
        .read_as::<ProductName>()
        .order_by(Product::NAME.asc())
        .view(
            Route::list(
                "supply.catalog_v1",
                "/api/v1/catalog/",
                |view: ListView<Product>| async move {
                    view.json(view.objects().page(view.page()?).await?)
                },
            )
            .public()
            .version("v1"),
        )
}

async fn search(view: ListView<Product>) -> Result<Response> {
    let mut items = view.objects();
    if let Some(term) = view.query::<&str>("q")?.filter(|q| !q.is_empty()) {
        items = items.filter(Product::NAME.contains(term));
    }
    view.json(items.page(view.page()?).await?)
}

// Purchase responses and the public catalog show the same product details.
// A staff member opening either view still sees only this projection.
pub(super) fn card() -> Resource<Product> {
    Resource::new().read_as::<ProductCard>()
}

pub(super) fn catalog() -> Resource<Product> {
    card()
        .name("catalog.items")
        .pages("/catalog/")
        .api("/api/catalog/")
        .view(
            Route::list("supply.catalog_v2", "/api/v2/catalog/", search)
                .public()
                .query("q")
                .version("v2"),
        )
        .search(Product::NAME)
        .search(Product::SKU.storage())
        .filter_by(Product::SKU)
        .sortable(Product::NAME)
        .sortable(Product::SKU)
        .order_by((Product::NAME.asc(), Product::SKU.asc()))
}

fn low_stock() -> Filter<Product> {
    Product::ON_HAND.compare_column(Compare::Lte, Product::REORDER_AT)
}

// Keep the caller's authenticated resource, order and page size. This
// selection powers the stock desk, grouped report and both exports.
#[queryset(Product)]
impl ProductQueries {
    pub(super) fn low_inventory(self) -> Self {
        self.filter(low_stock())
    }
}

fn deficit(count: i64, threshold: i64) -> String {
    threshold.saturating_sub(count).max(0).to_string()
}

// The generic admin cell only receives values visible on this page.
fn shortage(item: &serde_json::Value) -> Option<String> {
    let count = |key: &str| item.get(key)?.as_str()?.parse::<i64>().ok();
    Some(deficit(count("on_hand")?, count("reorder_at")?))
}

// Columns shared with the inventory admin. Each is checked against the
// caller before the report maps the page into spreadsheet cells.
projection! {
    #[projection(read)]
    #[derive(serde::Serialize, serde::Deserialize)]
    pub(super) StockLine for Product { name, id, sku, on_hand, reorder_at }
}

impl StockLine {
    pub(super) fn shortage(&self) -> String {
        deficit(self.on_hand, self.reorder_at)
    }
}

pub(super) fn stock() -> Resource<Product> {
    STOCK
        .builder()
        .narrow(|actor| {
            if actor.is_some_and(inventory_reader) {
                Filter::all()
            } else {
                Filter::none()
            }
        })
        .api("/api/inventory/")
        .with_schema(Schema::new().update_inputs(movements::inputs()))
        .on_update(movements::record)
        .search(Product::NAME)
        .search(Product::SKU.storage())
        .filter_by(Product::ON_HAND)
        .filter_by_as(Product::REORDER_AT, "threshold")
        .sortable(Product::ON_HAND)
        .sortable(Product::REORDER_AT)
        .order_by(Product::ID.asc())
        .admin(
            Admin::at("/admin/inventory/")
                .group("Supply")
                .label("재고 관리")
                .columns::<StockLine>()
                .computed_text(
                    "shortage",
                    "부족 수량",
                    &["on_hand", "reorder_at"],
                    shortage,
                )
                .search(Product::NAME)
                .search_exact_if(Product::SKU.storage(), manager)
                .condition_if("low", "발주 기준 이하", low_stock(), manager)
                .sortable(Product::ON_HAND)
                .list_edit(Product::ON_HAND),
        )
        .admin_page("stock", "재고 현황", |view| async move {
            Response::redirect(&view.url_for("supply.restock", &[])?)
        })
        .admin_page_for("pending", "승인 대기 발주", manager, |view| async move {
            Response::redirect(&view.url_for_query(
                "purchasing.admin_items_list",
                &[],
                &[("status", "pending")],
            )?)
        })
        .admin_page("low", "재고 부족 목록 내려받기", |view| async move {
            Response::json_attachment(
                "restock.json",
                view.objects().low_inventory().page(view.page()?).await?,
            )
        })
        .admin_page("thresholds", "발주 기준별 재고 집계", |view| async move {
            let p = Product::cols();
            let groups = view
                .objects()
                .low_inventory()
                .group_by(p.reorder_at)
                .annotate((p.id.count(), p.on_hand.sum()))
                .page(view.page()?)
                .await?;
            let totals = groups.map(|(threshold, (items, units))| {
                serde_json::json!({
                    "reorder_at": threshold.to_string(),
                    "products": items.to_string(),
                    "on_hand": units.map(|value| value.to_string()),
                })
            });
            Response::json_attachment("thresholds.json", totals)
        })
        .admin_page("low-csv", "재고 부족 CSV", |view| async move {
            let stock = view
                .objects()
                .select::<StockLine>()
                .low_inventory()
                .page(view.page()?)
                .await?;
            // Stream only the projected page. A slow reader does not keep
            // the membership check or its database snapshot open.
            let rows = stock.items.into_iter().map(|line| {
                [
                    line.id.to_string(),
                    spreadsheet_text(&line.sku.0),
                    spreadsheet_text(&line.name),
                    line.on_hand.to_string(),
                    line.reorder_at.to_string(),
                    line.shortage(),
                ]
            });
            Response::csv_attachment(
                "restock.csv",
                [
                    "상품 ID",
                    "품번",
                    "상품명",
                    "현재 수량",
                    "발주 기준 수량",
                    "부족 수량",
                ],
                rows,
            )?
            .with_header("X-App-Page", &stock.page.to_string())
        })
}

// This staff download targets spreadsheet users. The JSON download keeps
// the original values, including leading signs, for programmatic use.
fn spreadsheet_text(value: &str) -> String {
    let first = value.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if first.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
        || value.starts_with(['\t', '\r', '\n'])
    {
        format!("\t{value}")
    } else {
        value.to_owned()
    }
}
