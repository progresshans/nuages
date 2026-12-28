pub(super) mod copy;
pub(super) mod rename;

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
    #[column(max_len = 40)]
    title: Option<String>,
    #[column(min = 0)]
    old_limit: Option<i64>,
    old_rank: Option<i64>,
}

#[derive(Model)]
#[model(name = "orders.Organization", table = "upgrade_org")]
struct Expanded {
    id: Key<Self>,
    slug: String,
    #[column(max_len = 80)]
    title: Option<String>,
    #[column(min = 0)]
    capacity: Option<i64>,
    rank_order: Option<i64>,
    #[column(default = false)]
    verified: bool,
    active: bool,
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

pub(super) fn expanded(app: App) -> App {
    app.model::<Expanded>()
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

#[test]
fn preview_explicit_edits_without_recording_or_disclosing_the_fill_value() -> Result<()> {
    use super::MigrationChange;
    let root = tempfile::tempdir()?;
    let old = original(App::new("Orders")).project(root.path())?;
    let path = old.migrations().make()?.unwrap();
    let bytes = std::fs::read(&path)?;
    let current = upgraded(App::new("Orders")).project(root.path())?;
    let migrations = current.migrations();
    let upgrades = [
        Upgrade::fill::<Purchase>("currency", "KRW"),
        Upgrade::rename::<Purchase>("old_reference", "reference"),
    ];
    assert!(migrations.preview().is_err());
    assert!(migrations.preview_with(&upgrades[..1]).is_err());
    let preview = migrations.preview_with(&upgrades)?.unwrap();
    assert_eq!(
        (preview.id, preview.version, preview.reversible),
        (2, 3, false)
    );
    assert_eq!(
        preview.changes,
        [
            MigrationChange::RenameColumn {
                model: "orders.Purchase".into(),
                from: "old_reference".into(),
                to: "reference".into()
            },
            MigrationChange::AlterColumn {
                model: "orders.Purchase".into(),
                column: "currency".into(),
                change: super::ColumnChange::Fill
            }
        ]
    );
    assert!(!serde_json::to_string(&preview)?.contains("KRW"));
    assert_eq!(std::fs::read_dir(path.parent().unwrap())?.count(), 1);
    assert_eq!(std::fs::read(path)?, bytes);
    assert!(migrations.make_with(&upgrades)?.is_some());
    assert!(migrations.preview()?.is_none());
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

fn field_edits() -> [Upgrade; 5] {
    [
        Upgrade::fill_bool::<Expanded>("verified", true),
        Upgrade::rename::<Expanded>("old_limit", "capacity"),
        Upgrade::rename::<Expanded>("old_rank", "rank_order"),
        Upgrade::widen::<Expanded>("title"),
        Upgrade::fill_bool::<Expanded>("active", false),
    ]
}

#[test]
fn replay_rejects_other_changes_hidden_in_a_field_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let before = Migrations::new(dir.path())
        .model::<Organization>()
        .schema()?;
    let mut after = Migrations::new(dir.path()).model::<Expanded>().schema()?;
    let changes = super::upgrade::requested(&before, &mut after, &field_edits())?;
    assert!(super::upgrade::replay(&before, &after, &changes)?);
    let rejects = |name: &str, change: fn(&mut super::schema::Column)| {
        let mut altered = after.clone();
        let table = altered.models.get_mut(Expanded::NAME).unwrap();
        change(table.columns.iter_mut().find(|c| c.name == name).unwrap());
        assert!(!matches!(
            super::upgrade::replay(&before, &altered, &changes),
            Ok(true)
        ));
    };
    rejects("title", |c| c.max_len = Some(39));
    rejects("title", |c| c.nullable = false);
    rejects("capacity", |c| c.min = None);
    rejects("verified", |c| c.nullable = true);
    rejects("active", |c| c.unique = true);
    Ok(())
}

pub(super) async fn expand(pool: &Pool, migrations: &Migrations) -> Result<i64> {
    db::query("UPDATE upgrade_org SET title=?,old_limit=0,old_rank=-3 WHERE slug='a'")
        .bind("공".repeat(40))
        .execute(pool)
        .await?;
    db::query("INSERT INTO upgrade_org(slug) VALUES ('blank'), ('retired')")
        .execute(pool)
        .await?;
    let high = db::query_scalar::<i64>("SELECT id FROM upgrade_org WHERE slug='retired'")
        .fetch_one(pool)
        .await?;
    db::query("DELETE FROM upgrade_org WHERE id=?")
        .bind(high)
        .execute(pool)
        .await?;
    let edits = field_edits();
    assert!(migrations.make().is_err());
    // A model default cannot silently decide the value for existing rows.
    assert!(migrations.make_with(&edits[1..]).is_err());
    assert!(migrations.make_with(&edits)?.is_some());
    assert!(migrations.make()?.is_none());
    Ok(high)
}

pub(super) async fn verify_expanded(pool: &Pool, project: &Project, high: i64) -> Result<()> {
    project.migration_command("apply").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let saved: (String, i64, i64, bool, bool) = db::query_as(
        "SELECT o.title,o.capacity,o.rank_order,o.verified,o.active
         FROM upgrade_org o JOIN upgrade_purchase p ON p.org_id=o.id
         JOIN upgrade_detail d ON p.id=d.purchase_id AND d.org_id=o.id WHERE o.slug='a'",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(saved, ("공".repeat(40), 0, -3, true, false));
    let nulls: i64 = db::query_scalar(
        "SELECT id FROM upgrade_org WHERE slug='blank' AND title IS NULL
         AND capacity IS NULL AND rank_order IS NULL AND verified=1 AND active=0",
    )
    .fetch_one(pool)
    .await?;
    assert!(nulls < high);
    db::query("INSERT INTO upgrade_org(slug,title,active) VALUES ('new',?,1)")
        .bind("음".repeat(80))
        .execute(pool)
        .await?;
    let next: i64 =
        db::query_scalar("SELECT id FROM upgrade_org WHERE slug='new' AND verified=0 AND active=1")
            .fetch_one(pool)
            .await?;
    assert!(next > high);
    for statement in [
        "INSERT INTO upgrade_org(slug) VALUES ('missing')",
        "UPDATE upgrade_org SET verified=2",
        "UPDATE upgrade_org SET capacity=-1",
        "DELETE FROM upgrade_org WHERE slug='a'",
    ] {
        assert!(
            db::query(statement).execute(pool).await.is_err(),
            "{statement}"
        );
    }
    assert!(
        db::query("UPDATE upgrade_org SET title=? WHERE id=?")
            .bind("음".repeat(81))
            .bind(next)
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
    let next = expanded(App::new("orders")).project(root.path())?;
    let high = expand(&pool, next.migrations()).await?;
    verify_expanded(&pool, &next, high).await?;
    let base = || expanded(App::new("orders"));
    let source = copy::initial(base()).project(root.path())?;
    let high = copy::seed(&pool, &source).await?;
    let next = copy::copied(base()).project(root.path())?;
    copy::author(next.migrations())?;
    db::query("CREATE VIEW report_total AS SELECT amount FROM upgrade_total")
        .execute(&pool)
        .await?;
    assert!(next.migration_command("apply").await.is_err());
    assert!(next.migration_command("status").await?.contains("pending"));
    let saved: i64 = db::query_scalar("SELECT MIN(amount) FROM report_total")
        .fetch_one(&pool)
        .await?;
    assert_eq!(saved, i64::MIN);
    db::query("DROP VIEW report_total").execute(&pool).await?;
    copy::verify(&pool, &next, high).await?;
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
    let status = next.status(&mut conn).await?;
    let pending = &status.entries[1];
    assert_eq!(
        (pending.id, pending.state),
        (2, crate::data::MigrationState::Pending)
    );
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
