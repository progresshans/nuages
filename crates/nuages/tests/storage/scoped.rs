//! Storage callers can reuse one query across tenants. The transaction,
//! including each nested relationship predicate, supplies the scope.
use nuages::prelude::*;
use serde_json::json;
use tempfile::TempDir;

#[derive(Model)]
#[model(name = "warehouse.Organization", table = "warehouse_organization")]
struct Organization {
    id: Key<Organization>,
    name: String,
}

#[derive(Model)]
#[model(name = "warehouse.Item", table = "warehouse_item",
        scope = owner, unique(owner, sku))]
struct Item {
    id: Key<Item>,
    #[column(on_delete = Restrict)]
    owner: Ref<Organization>,
    #[column(max_len = 40)]
    sku: String,
    #[column(min = 0)]
    stock: i64,
    balance: Option<i64>,
}

// Deliberately use another logical name for the same scope key.
#[derive(Model)]
#[model(name = "warehouse.Movement", table = "warehouse_movement", scope = organization)]
struct Movement {
    id: Key<Movement>,
    #[column(on_delete = Restrict)]
    organization: Ref<Organization>,
    #[column(on_delete = Restrict)]
    item: Ref<Item>,
}

fn values(sku: &str, stock: i64) -> Vec<Assignment<Item>> {
    ItemCreate {
        sku: sku.to_owned(),
        stock,
        balance: None,
    }
    .into_assignments()
}

async fn setup() -> Result<(TempDir, Application, Key<Organization>, Key<Organization>)> {
    let root = tempfile::tempdir()?;
    let project = App::new("Warehouse")
        .model::<Organization>()
        .model::<Item>()
        .model::<Movement>()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let a = tx.insert(vec![Organization::NAME.set("A".into())]).await?;
    let b = tx.insert(vec![Organization::NAME.set("B".into())]).await?;
    tx.commit().await?;
    Ok((root, app, a.id, b.id))
}

#[tokio::test]
async fn scope_is_mandatory_for_reads_writes_and_nested_exists() -> Result<()> {
    let (_root, app, a, b) = setup().await?;
    let all = Query::<Item>::new(Filter::all());
    let child = Filter::related(Item::OWNER, Filter::related(Movement::ITEM, Filter::all()));
    let owners = Query::new(child.clone());
    let mut tx = app.transaction().await?;
    assert!(matches!(tx.count(&all).await, Err(Error::Forbidden)));
    assert!(matches!(
        tx.exists(&Query::new(Filter::all().or(!child))).await,
        Err(Error::Forbidden)
    ));
    let mut supplied = values("same", 5);
    supplied.push(Item::OWNER.set(Ref::new(b)));
    assert!(matches!(tx.insert(supplied).await, Err(Error::Forbidden)));
    tx.scope(a)?;
    tx.scope(a)?;
    assert!(matches!(tx.scope(b), Err(Error::Forbidden)));
    let local = tx.insert(values("same", 5)).await?;
    assert_eq!(local.owner.id(), a);
    let second = tx.insert(values("second", 7)).await?;
    assert!(matches!(
        tx.lock_one(&all).await,
        Err(Error::MultipleObjects)
    ));
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    tx.scope(b)?;
    let mut supplied = values("same", 11);
    supplied.push(Item::OWNER.set(Ref::new(b)));
    let foreign = tx.insert(supplied).await?;
    tx.insert(vec![Movement::ITEM.set(Ref::new(foreign.id))])
        .await?;
    assert_eq!(tx.lock_one(&all).await?.id, foreign.id);
    assert_eq!(tx.keys(&owners).await?, [b]);
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    assert!(!tx.exists(&owners).await?);
    let disjunction = Query::new(
        Item::OWNER
            .belongs_to(b)
            .or(!Item::SKU.eq("missing".into())),
    );
    assert_eq!(tx.count(&disjunction).await?, 2);
    let exclude_other = Item::exclude(|c| c.owner.belongs_to(b));
    assert_eq!(tx.keys(&exclude_other).await?, [local.id, second.id]);
    let selected = disjunction.filter(Item::ID.is_in([local.id, foreign.id, second.id]));
    assert_eq!(tx.keys(&selected).await?, [local.id, second.id]);
    let first = tx.page(&selected, 1, 1).await?;
    let last = tx.page(&selected, 2, 1).await?;
    assert!(first.has_next && !last.has_next);
    assert_eq!((first.items[0].id, last.items[0].id), (local.id, second.id));
    assert!(matches!(
        tx.lock(&all, foreign.id).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        tx.update(&all, foreign.id, None, vec![Item::STOCK.set(0)])
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        tx.delete(&all, foreign.id, None).await,
        Err(Error::NotFound)
    ));
    let mut invalid = values("forged", 5);
    invalid.push(Item::OWNER.set(Ref::new(b)));
    assert!(matches!(tx.insert(invalid).await, Err(Error::Forbidden)));
    assert!(matches!(
        tx.update(&all, local.id, None, vec![Item::OWNER.set(Ref::new(b))])
            .await,
        Err(Error::Forbidden)
    ));
    assert_eq!(tx.lock(&all, local.id).await?.owner.id(), a);
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    assert!(matches!(
        tx.insert(vec![Movement::ITEM.set(Ref::new(foreign.id))])
            .await,
        Err(Error::Constraint)
    ));
    tx.rollback().await?;
    let mut tx = app.transaction().await?;
    tx.scope(b)?;
    assert_eq!(tx.get(&all, foreign.id).await?.stock, 11);
    tx.commit().await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn integer_assignments_preserve_precision_and_reject_invalid_values_before_writing()
-> Result<()> {
    let (_root, app, a, _) = setup().await?;
    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    let all = Query::<Item>::new(Filter::all());
    for invalid in [
        json!(1),
        json!(true),
        json!("-0"),
        json!("01"),
        json!("+1"),
        json!("1.0"),
        json!(" 2"),
        json!("9223372036854775808"),
        json!("-9223372036854775809"),
    ] {
        assert!(matches!(
            Item::assignment(Item::BALANCE.field(), invalid),
            Err(Error::Invalid("balance"))
        ));
    }
    assert!(matches!(
        Item::assignment(Item::STOCK.field(), json!("-1")),
        Err(Error::Invalid("stock"))
    ));
    assert!(matches!(
        tx.insert(values("invalid", -1)).await,
        Err(Error::Invalid("stock"))
    ));
    assert!(!tx.exists(&all).await?);
    let row = tx.insert(values("edge", i64::MAX)).await?;
    assert_eq!(row.value(Item::STOCK.field()), json!(i64::MAX.to_string()));
    assert_eq!(row.value(Item::BALANCE.field()), json!(null));
    let minimum = Item::assignment(Item::BALANCE.field(), json!(i64::MIN.to_string()))?;
    tx.update(&all, row.id, None, vec![minimum]).await?;
    let selected = all.clone().filter(Filter::eq(
        Item::BALANCE.field(),
        json!(i64::MIN.to_string()),
    )?);
    let current = tx.lock_one(&selected).await?;
    assert_eq!(current.balance, Some(i64::MIN));
    assert_eq!(
        current.value(Item::BALANCE.field()),
        json!(i64::MIN.to_string())
    );
    assert!(matches!(
        tx.update(
            &all,
            row.id,
            None,
            vec![Item::BALANCE.set(None), Item::STOCK.set(-1)]
        )
        .await,
        Err(Error::Invalid("stock"))
    ));
    assert_eq!(tx.get(&all, row.id).await?.balance, Some(i64::MIN));
    tx.rollback().await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn batch_changes_keep_scope_and_roll_back_earlier_chunks() -> Result<()> {
    let (_root, app, a, b) = setup().await?;
    let all = Query::<Item>::new(Filter::all());
    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    let mut rows = Vec::new();
    for n in 0..325 {
        let mut row = values(&format!("item-{n}"), 5);
        if n % 2 != 0 {
            row.reverse()
        }
        rows.push(row);
    }
    assert_eq!(tx.insert_many::<Item>(rows).await?, 325);
    let keys = tx.keys(&all).await?;
    let last = *keys.last().unwrap();
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    tx.scope(b)?;
    let foreign = tx.insert(values("foreign", 4)).await?.id;
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    assert!(matches!(
        tx.lock_many(&all, &[foreign]).await,
        Err(Error::NotFound)
    ));
    let mut changes = keys.iter().map(|k| (*k, 1)).collect::<Vec<_>>();
    changes.push((foreign, 4));
    assert!(matches!(
        tx.set_many(&all, Item::STOCK, changes).await,
        Err(Error::NotFound)
    ));
    // Even if the caller catches the error, the first chunk cannot commit.
    assert!(tx.commit().await.is_err());

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    assert!(matches!(
        tx.savepoint(async |inner| inner
            .delete_many(&all, &[(keys[0], None), (foreign, None)])
            .await)
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        tx.savepoint(async |inner| inner
            .update_many(&all, vec![(last, None, vec![Item::OWNER.set(Ref::new(b))])])
            .await)
            .await,
        Err(Error::Forbidden)
    ));
    assert_eq!(
        tx.delete_where(&Item::filter(|i| i.sku.eq("foreign".into())))
            .await?,
        0
    );
    let reversed = [last, keys[0]];
    let rows = tx
        .lock_many(&all.clone().order_by(Item::ID.desc()), &reversed)
        .await?;
    assert_eq!(
        rows.iter().map(|r| (r.id, r.stock)).collect::<Vec<_>>(),
        [(keys[0], 5), (last, 5)]
    );
    let assignments = keys.iter().map(|k| (*k, 7)).collect();
    assert_eq!(
        tx.set_many(&all, Item::STOCK, assignments).await?,
        keys.len()
    );
    tx.set_many(&all, Item::BALANCE, vec![(keys[0], Some(-2)), (last, None)])
        .await?;
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    let rows = tx.all(&all).await?;
    assert!(rows.iter().all(|item| item.stock == 7));
    assert_eq!(rows[0].balance, Some(-2));
    assert!(rows.last().unwrap().balance.is_none());
    let mut duplicate = (0..325)
        .map(|n| values(&format!("more-{n}"), 1))
        .collect::<Vec<_>>();
    duplicate.push(values("item-1", 99));
    assert!(matches!(
        tx.insert_many::<Item>(duplicate).await,
        Err(Error::Duplicate)
    ));
    assert!(tx.commit().await.is_err());
    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    assert_eq!(tx.count(&all).await?, 325);
    tx.rollback().await?;
    app.close().await;
    Ok(())
}
