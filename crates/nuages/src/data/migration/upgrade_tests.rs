use super::{Migrations, Upgrade};
use crate::{
    App, Error, Project, Result,
    data::{Key, Model, Ref},
    db::{self, Pool},
};

#[derive(Model)]
#[model(name = "orders.Organization", table = "upgrade_org")]
struct Organization {
    id: Key<Self>,
    slug: String,
}

#[derive(Model)]
#[model(name="orders.Purchase",table="upgrade_purchase",scope=org,unique(org,code),index(org,amount),audit=Required)]
struct Initial {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    org: Ref<Organization>,
    #[column(max_len = 30)]
    code: String,
    #[column(max_len = 80)]
    old_reference: String,
    #[column(min = 0)]
    amount: i64,
}

#[derive(Model)]
#[model(name="orders.Purchase",table="upgrade_purchase",scope=org,unique(org,code),index(org,amount),audit=Required)]
struct Purchase {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    org: Ref<Organization>,
    #[column(max_len = 30)]
    code: String,
    #[column(max_len = 3)]
    currency: String,
    #[column(max_len = 80)]
    reference: String,
    #[column(min = 0)]
    amount: i64,
}

#[derive(Model)]
#[model(name="orders.Detail",table="upgrade_detail",scope=org)]
struct Detail {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    org: Ref<Organization>,
    #[column(on_delete=Restrict)]
    purchase: Ref<Purchase>,
}

pub(super) fn original(app: App) -> App {
    app.model::<Organization>()
        .model::<Initial>()
        .model::<Detail>()
}
pub(super) fn upgraded(app: App) -> App {
    app.model::<Organization>()
        .model::<Purchase>()
        .model::<Detail>()
}

pub(super) fn author(m: &Migrations) -> Result<()> {
    let rename = || Upgrade::rename::<Purchase>("old_reference", "reference");
    let fill = |value: &str| Upgrade::fill::<Purchase>("currency", value);
    assert!(m.make().is_err());
    assert!(m.make_with(&[rename()]).is_err());
    assert!(m.make_with(&[rename(), fill("LONG")]).is_err());
    assert!(m.make_with(&[rename(), fill("KRW"), fill("USD")]).is_err());
    assert!(m.make_with(&[fill("KRW"), rename()])?.is_some());
    assert!(m.make()?.is_none());
    Ok(())
}

pub(super) async fn seed(pool: &Pool) -> Result<(i64, i64)> {
    db::query("INSERT INTO upgrade_org(slug) VALUES ('a')")
        .execute(pool)
        .await?;
    db::query(
        "INSERT INTO upgrade_purchase(org_id,code,old_reference,amount)
        SELECT id,'first','첫 기록',5000 FROM upgrade_org",
    )
    .execute(pool)
    .await?;
    db::query(
        "INSERT INTO upgrade_purchase(org_id,code,old_reference,amount)
        SELECT id,'last','old',7000 FROM upgrade_org",
    )
    .execute(pool)
    .await?;
    let ids: Vec<i64> = db::query_scalar("SELECT id FROM upgrade_purchase ORDER BY id")
        .fetch_all(pool)
        .await?;
    let [first, last] = ids[..] else {
        return Err(Error::Internal);
    };
    db::query("DELETE FROM upgrade_purchase WHERE id=?")
        .bind(last)
        .execute(pool)
        .await?;
    db::query(
        "INSERT INTO upgrade_detail(org_id,purchase_id) SELECT org_id,id FROM upgrade_purchase",
    )
    .execute(pool)
    .await?;
    db::query(
        "INSERT INTO nuages_audit(request_id,actor_id,resource,object_id,action,changed_fields)
        VALUES ('req',1,'orders',?,'created','[]')",
    )
    .bind(first)
    .execute(pool)
    .await?;
    Ok((first, last))
}

pub(super) async fn verify(
    pool: &Pool,
    project: &Project,
    (first, last): (i64, i64),
) -> Result<()> {
    project.migration_command("apply").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let found: i64 = db::query_scalar(
        "SELECT p.id FROM upgrade_purchase p JOIN upgrade_detail d
        ON p.org_id=d.org_id AND p.id=d.purchase_id JOIN nuages_audit a ON a.object_id=p.id
        WHERE p.reference='첫 기록' AND p.amount=5000 AND p.currency='KRW' AND a.request_id='req'",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(found, first);
    for value in ["NULL", "'LONG'"] {
        assert!(
            db::query(format!("UPDATE upgrade_purchase SET currency={value}"))
                .execute(pool)
                .await
                .is_err()
        );
    }
    assert!(
        db::query(
            "INSERT INTO upgrade_purchase(org_id,code,reference,amount)
             SELECT id,'missing','test',1 FROM upgrade_org"
        )
        .execute(pool)
        .await
        .is_err()
    );
    db::query(
        "INSERT INTO upgrade_purchase(org_id,code,reference,currency,amount)
         SELECT id,'new','test','USD',1 FROM upgrade_org",
    )
    .execute(pool)
    .await?;
    let id: i64 = db::query_scalar("SELECT id FROM upgrade_purchase WHERE code='new'")
        .fetch_one(pool)
        .await?;
    assert!(id > last);
    assert!(
        db::query("DELETE FROM upgrade_purchase WHERE id=?")
            .bind(first)
            .execute(pool)
            .await
            .is_err()
    );
    app.close().await;
    project.migration_command("status").await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn rebuilds_parent_with_children_and_replays_on_empty_database() -> Result<()> {
    let root = tempfile::tempdir()?;
    let initial = original(App::new("orders")).project(root.path())?;
    initial.migrations().make()?;
    initial.migration_command("apply").await?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 1, db::Open::Start)
        .await?;
    let ids = seed(&pool).await?;
    let next = upgraded(App::new("orders")).project(root.path())?;
    author(next.migrations())?;
    verify(&pool, &next, ids).await?;
    pool.close().await;
    let fresh = tempfile::tempdir()?;
    std::fs::create_dir(fresh.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(fresh.path(), 1, db::Open::Apply)
        .await?;
    pool.migrate(next.migrations(), "apply").await?;
    pool.migrate(next.migrations(), "check").await?;
    pool.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn rolls_back_a_failed_rewrite_and_preserves_an_empty_tables_sequence() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};
    let root = tempfile::tempdir()?;
    let mut conn = SqliteConnection::connect("sqlite::memory:").await?;
    let migrations = || Migrations::new(root.path()).model::<Organization>();
    let initial = migrations().model::<Initial>();
    initial.make()?;
    initial.apply(&mut conn).await?;
    sqlx::raw_sql(
        "INSERT INTO upgrade_org(slug) VALUES ('a');
         INSERT INTO upgrade_purchase(id,org_id,code,old_reference,amount)
             VALUES (41,1,'first','existing',1);
         CREATE VIEW external_report AS SELECT old_reference FROM upgrade_purchase;",
    )
    .execute(&mut conn)
    .await?;
    let next = migrations().model::<Purchase>();
    author(&next)?;
    // The external view becomes invalid during DROP + RENAME. SQLite must
    // restore the source, sequence and history, including FK enforcement.
    assert!(next.apply(&mut conn).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("PRAGMA foreign_keys")
            .fetch_one(&mut conn)
            .await?,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT * FROM external_report")
            .fetch_one(&mut conn)
            .await?,
        "existing"
    );
    assert!(next.status(&mut conn).await?.contains("000002 pending"));
    sqlx::raw_sql("DROP VIEW external_report; DELETE FROM upgrade_purchase;")
        .execute(&mut conn)
        .await?;
    assert_eq!(next.apply(&mut conn).await?, 1);
    let inserted = sqlx::query(
        "INSERT INTO upgrade_purchase(org_id,code,reference,currency,amount)
         VALUES (1,'new','ref','USD',2)",
    )
    .execute(&mut conn)
    .await?;
    assert!(inserted.last_insert_rowid() > 41);
    Ok(())
}
