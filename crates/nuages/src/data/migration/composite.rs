//! Drive the actual constraints directly, independently of ORM validation.
use super::Migrations;
use crate::{
    App, Error, Result,
    data::{Key, Model, Ref},
    db::{self, Dialect, Pool},
};

#[test]
fn explicit_upgrades_cannot_rewrite_a_tuple_identity() -> Result<()> {
    macro_rules! record {
        ($model:ident, $size:literal) => {
            #[derive(Model)]
            #[model(name = "store.Local", table = "store_local", primary_key(region, slot))]
            struct $model {
                #[column(max_len = $size)]
                region: String,
                slot: i64,
            }
        };
    }
    record!(Prior, 8);
    record!(Changed, 24);
    let root = tempfile::tempdir()?;
    let initial = Migrations::new(root.path()).composite::<Prior>();
    let first = initial.make()?.unwrap();
    let original = std::fs::read(&first)?;
    let changed = Migrations::new(root.path()).composite::<Changed>();
    let widen = changed.widen("store.Local", "region")?;
    assert!(matches!(changed.make_with(&[widen]), Err(Error::Schema(_))));
    assert_eq!(std::fs::read(first)?, original);
    assert!(initial.make()?.is_none());
    Ok(())
}

#[derive(Model)]
#[model(name = "test.Organization", table = "fixture_org")]
struct Organization {
    id: Key<Organization>,
    slug: String,
}

#[derive(Model)]
#[model(name="test.Category",table="fixture_category",scope=owner)]
struct Category {
    id: Key<Category>,
    #[column(on_delete=Restrict)]
    owner: Ref<Organization>,
}

#[derive(Model)]
#[model(name="test.Item",table="fixture_item",scope=organization,
    unique(organization, code), index(organization, category), index(organization, units))]
struct Item {
    id: Key<Item>,
    #[column(on_delete=Restrict)]
    organization: Ref<Organization>,
    #[column(on_delete=Restrict)]
    category: Option<Ref<Category>>,
    #[column(max_len = 128)]
    code: String,
    #[column(min = 1)]
    units: i64,
}

pub(super) fn register(app: App) -> App {
    // Reverse dependency order and different source/target scope names.
    app.model::<Item>()
        .model::<Category>()
        .model::<Organization>()
}

pub(super) async fn exercise(pool: &Pool, migrations: &Migrations) -> Result<()> {
    db::query("INSERT INTO fixture_org(slug) VALUES ('one'),('two')")
        .execute(pool)
        .await?;
    let orgs: Vec<i64> = db::query_scalar("SELECT id FROM fixture_org ORDER BY slug")
        .fetch_all(pool)
        .await?;
    let [a, b] = orgs[..] else {
        return Err(Error::Internal);
    };
    db::query("INSERT INTO fixture_category(owner_id) VALUES (?)")
        .bind(a)
        .execute(pool)
        .await?;
    let category: i64 = db::query_scalar("SELECT id FROM fixture_category")
        .fetch_one(pool)
        .await?;
    let insert = |org: i64, code: &str, reference: Option<i64>, units: i64| {
        db::query(
            "INSERT INTO fixture_item(organization_id,code,category_id,units) VALUES (?,?,?,?)",
        )
        .bind(org)
        .bind(code)
        .bind(reference)
        .bind(units)
    };
    insert(a, "shared", Some(category), i64::MAX)
        .execute(pool)
        .await?;
    insert(b, "shared", None, 1).execute(pool).await?;
    let duplicate = insert(a, "shared", None, 1)
        .execute(pool)
        .await
        .map_err(Error::from);
    assert!(matches!(duplicate, Err(Error::Duplicate)));
    for bad in [
        insert(b, "other", Some(category), 1),
        insert(b, "zero", None, 0),
    ] {
        assert!(matches!(
            bad.execute(pool).await.map_err(Error::from),
            Err(Error::Constraint)
        ));
    }
    // Use a distinct code to isolate FK behavior from unique-key conflicts.
    db::query("UPDATE fixture_item SET code='distinct' WHERE category_id=?")
        .bind(category)
        .execute(pool)
        .await?;
    let cross = db::query("UPDATE fixture_item SET organization_id=? WHERE category_id=?")
        .bind(b)
        .bind(category)
        .execute(pool)
        .await
        .map_err(Error::from);
    assert!(matches!(cross, Err(Error::Constraint)));
    let max: i64 = db::query_scalar("SELECT units FROM fixture_item WHERE organization_id=?")
        .bind(a)
        .fetch_one(pool)
        .await?;
    assert_eq!(max, i64::MAX);

    let history = migrations.ready()?;
    let table = &history.latest.models["test.Item"];
    for fields in [
        ["organization_id", "category_id"],
        ["organization_id", "units"],
    ] {
        verify_index(pool, table, &fields).await?;
    }
    pool.migrate(migrations, "apply").await?;
    pool.migrate(migrations, "check").await?;
    Ok(())
}

pub(super) async fn verify_index(pool: &Pool, table: &super::Table, fields: &[&str]) -> Result<()> {
    let columns: Vec<String> = fields.iter().map(|field| field.to_string()).collect();
    let index = table.index_name(&columns);
    let sql = match pool.dialect() {
        Dialect::Sqlite => "SELECT name FROM pragma_index_info(?) ORDER BY seqno",
        Dialect::Postgres => {
            "SELECT a.attname::text FROM pg_index i
            JOIN pg_class c ON c.oid=i.indexrelid
            JOIN LATERAL unnest(i.indkey) WITH ORDINALITY k(n,ord) ON true
            JOIN pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=k.n
            WHERE c.relname=? AND i.indrelid=to_regclass(?) ORDER BY k.ord"
        }
        Dialect::MySql => {
            "SELECT COLUMN_NAME FROM information_schema.statistics WHERE TABLE_SCHEMA=DATABASE()
            AND INDEX_NAME=? AND TABLE_NAME=? ORDER BY SEQ_IN_INDEX"
        }
    };
    let mut query = db::query_scalar(sql).bind(index);
    if pool.dialect() != Dialect::Sqlite {
        query = query.bind(table.name.clone());
    }
    let actual: Vec<String> = query.fetch_all(pool).await?;
    assert_eq!(actual, columns);
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_checks_scoped_keys_and_nullable_relationships() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = register(App::new("constraints")).project(root.path())?;
    let expected = project.constraint_plan()?;
    assert_eq!(expected.engine, "sqlite");
    assert!(!expected.verified);
    let keys = &expected.models["test.Item"];
    assert_eq!(keys.minimums["units"], 1);
    assert!(
        keys.references
            .iter()
            .any(|fk| fk.columns == ["organization_id", "category_id"]
                && fk.target_columns == ["owner_id", "id"])
    );
    assert!(project.verified_constraints().await.is_err());
    assert!(!project.database_path().unwrap().exists());
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 1, db::Open::Start)
        .await?;
    exercise(&pool, project.migrations()).await?;
    let actual = project.verified_constraints().await?;
    assert!(actual.verified);
    assert_eq!(actual.models, expected.models);
    // A conditional index must not stand in for a declared full one.
    let index = project.migrations().schema()?.models["test.Item"]
        .index_name(&["organization_id".into(), "units".into()]);
    db::query(format!("DROP INDEX {index}"))
        .execute(&pool)
        .await?;
    db::query(format!(
        "CREATE INDEX {index} ON fixture_item(organization_id, units) WHERE units > 2"
    ))
    .execute(&pool)
    .await?;
    let Err(Error::Schema(reason)) = project.verified_constraints().await else {
        panic!("partial index accepted as full")
    };
    assert!(
        reason.contains("fixture_item: missing index (organization_id, units)"),
        "{reason}"
    );
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM fixture_item")
        .fetch_one(&pool)
        .await?;
    assert!(count > 0);
    pool.close().await;
    Ok(())
}

#[test]
fn incompatible_scope_references_are_rejected_before_making_history() -> Result<()> {
    #[derive(Model)]
    #[model(name = "test.Unscoped", table = "fixture_unscoped")]
    struct Unscoped {
        id: Key<Unscoped>,
        #[column(on_delete=Restrict)]
        category: Ref<Category>,
    }
    #[derive(Model)]
    #[model(name="test.Mismatched",table="fixture_bad",scope=account)]
    struct Mismatched {
        id: Key<Mismatched>,
        #[column(on_delete=Restrict)]
        account: Ref<super::tests::Tag>,
        #[column(on_delete=Restrict)]
        category: Ref<Category>,
    }
    let root = tempfile::tempdir()?;
    let models = || {
        Migrations::new(root.path())
            .model::<Organization>()
            .model::<Category>()
            .model::<super::tests::Tag>()
    };
    assert!(matches!(
        models().model::<Unscoped>().make(),
        Err(Error::Schema(_))
    ));
    assert!(matches!(
        models().model::<Mismatched>().make(),
        Err(Error::Schema(_))
    ));
    assert!(std::fs::read_dir(root.path())?.next().is_none());
    Ok(())
}
