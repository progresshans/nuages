use super::*;

#[derive(ModelField, Debug, PartialEq, Eq)]
struct Sku(String);

#[derive(ModelField, Debug, PartialEq, Eq)]
struct Units(i64);

#[derive(Model)]
#[model(name = "inventory.Item", table = "custom_item")]
struct Item {
    id: Key<Self>,
    #[column(max_len = 32, unique)]
    code: Sku,
    #[column(min = 0)]
    stock: Units,
    overflow: Option<Units>,
}

struct Reorder(Units);

impl Lookup<Units> for Reorder {
    fn filter<M: Model>(self, column: Column<M, Units>) -> Filter<M> {
        column.storage().lte(self.0.0)
    }
}

pub(super) fn register(app: App) -> App {
    app.model::<Item>()
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let c = Item::cols();
    let sku = || Sku("SKU-100%_'한".into());
    let row = tx
        .insert(vec![c.code.set(sku()), c.stock.set(Units(2))])
        .await?;
    assert_eq!(row.code, sku());
    assert_eq!(row.overflow, None);
    assert_eq!(row.value(c.stock.field()), "2");
    let reorder = Item::filter(|c| c.stock.matches(Reorder(Units(2))))
        .filter_expr(c.code.storage().contains("%_'한"))
        .filter_expr(c.overflow.is_null());
    let preview = tx.preview_all(&reorder)?;
    assert!(!preview.sql.contains("한"));
    let saved = tx
        .update(
            &reorder,
            row.id,
            None,
            vec![c.stock.set(Units(4)), c.overflow.set(Some(Units(1)))],
        )
        .await?;
    assert_eq!(saved.stock, Units(4));
    assert!(!tx.exists(&reorder).await?);
    let item = Item::filter(|c| c.code.eq(sku())).filter_expr(c.overflow.storage().gt(0));
    let page = item
        .project((c.code, c.overflow))
        .page(&mut tx, 1, 5)
        .await?;
    assert_eq!(page.items, [(sku(), Some(Units(1)))]);
    assert!(matches!(
        tx.update(&item, row.id, None, vec![c.stock.set(Units(-1))])
            .await,
        Err(Error::Invalid("stock"))
    ));
    tx.commit().await
}
