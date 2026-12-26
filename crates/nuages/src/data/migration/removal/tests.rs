//! A populated table survives all three engines' removal paths. InnoDB
//! resumes after DDL and PostgreSQL starts again after a transaction rollback.
use crate::{
    App, Error, Project, Result,
    data::{Key, MigrationChange, Migrations, Model, Ref, Upgrade},
    db::{self, Dialect, Pool},
};
use std::{fs, path::Path};

#[derive(Model)]
#[model(name = "store.Office", table = "obsolete_office")]
struct Office {
    id: Key<Self>,
}

macro_rules! stock {
    ($model:ident, $max:literal $(, $field:ident: $kind:ty $(=> $rule:meta)? )*) => {
        #[derive(Model)]
        #[model(name = "store.Stock", table = "surviving_stock", index(units), check(units <= $max))]
        struct $model {
            id: Key<Self>,
            $( $(#[$rule])? $field: $kind, )*
            #[column(min = -3)]
            units: i64,
            #[column(max_len = 24, unique)]
            sku: String,
        }
    };
}

stock!(Old, 30, obsolete: String => column(max_len = 16, unique), location: Ref<Office> => column(on_delete = Restrict));
stock!(Renamed, 30, obsolete: String => column(max_len = 16, unique), office: Ref<Office> => column(on_delete = Restrict));
stock!(Shorter, 30, office: Ref<Office> => column(on_delete = Restrict));
stock!(Detached, 30);
stock!(Final, 20);

#[derive(Model)]
#[model(name = "store.Line", table = "surviving_line")]
struct Line {
    id: Key<Self>,
    #[column(on_delete = Cascade)]
    stock: Ref<Old>,
}

pub(in crate::data::migration) fn register(app: App) -> App {
    app.model::<Final>().model::<Line>()
}

#[test]
fn only_authorized_losses_can_enter_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Migrations::new(dir.path()).model::<Office>();
    let old = base.clone().model::<Old>();
    let file = old.make()?.unwrap();
    let original = fs::read(&file)?;
    let next = base.model::<Detached>();
    for edit in [
        Upgrade::drop_column::<Detached>("id"),
        Upgrade::drop_column::<Detached>("units"),
        Upgrade::drop_column::<Detached>("location_id"),
        Upgrade::drop_column::<Detached>("location"),
        Upgrade::drop_table("store.Office"),
    ] {
        assert!(next.make_with(&[edit]).is_err());
    }
    assert!(next.make().is_err());
    assert!(
        next.make_with(&[
            Upgrade::drop_column::<Detached>("location"),
            Upgrade::drop_column::<Detached>("obsolete")
        ])
        .is_err()
    );
    assert_eq!(fs::read(file)?, original);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);

    let path = old.make_with(&[Upgrade::drop_table("store.Stock")]);
    assert!(path.is_err());
    let only_office = Migrations::new(dir.path()).model::<Office>();
    let removal = only_office
        .make_with(&[Upgrade::drop_table("store.Stock")])?
        .unwrap();
    let mut tampered: serde_json::Value = serde_json::from_slice(&fs::read(&removal)?)?;
    tampered["operations"][0]["model"] = "store.Office".into();
    fs::write(&removal, serde_json::to_vec(&tampered)?)?;
    assert!(only_office.check_history().is_err());
    Ok(())
}

async fn apply_removal(pool: &Pool, project: &Project, change: Upgrade) -> Result<()> {
    let migrations = project.migrations();
    assert!(migrations.make().is_err());
    let preview = migrations
        .preview_with(std::slice::from_ref(&change))?
        .unwrap();
    assert_eq!((preview.version, preview.reversible), (8, false));
    let object = match &preview.changes[..] {
        [MigrationChange::DropColumn { table, column, .. }] => format!("{table}.{column}"),
        [MigrationChange::DropTable { table, .. }] => table.clone(),
        _ => return Err(Error::Internal),
    };
    migrations.make_with(&[change])?.unwrap();
    let plan = project.migration_command("plan").await?;
    assert!(plan.contains("irreversible") && plan.contains(&object));
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != Dialect::Sqlite {
        crate::data::migration::server::tests::interrupt_identity(pool, migrations, false).await?;
        if pool.dialect() == Dialect::MySql {
            let status = project.migration_command("status").await?;
            assert!(status.contains("observed=1/1"));
            if object == "surviving_stock.obsolete" {
                // Missing column alone is not evidence that the ALTER completed.
                db::query("CREATE INDEX unplanned ON surviving_stock(sku)")
                    .execute(pool)
                    .await?;
                assert!(project.migration_command("apply").await.is_err());
                db::query("DROP INDEX unplanned ON surviving_stock")
                    .execute(pool)
                    .await?;
            }
        }
    }
    if pool.dialect() == Dialect::Sqlite && object == "obsolete_office" {
        db::query("CREATE TABLE outside_fk (parent INTEGER REFERENCES obsolete_office(id) ON DELETE CASCADE)").execute(pool).await?;
        db::query("INSERT INTO outside_fk VALUES (1)")
            .execute(pool)
            .await?;
        assert!(project.migration_command("apply").await.is_err());
        let saved: i64 = db::query_scalar("SELECT parent FROM outside_fk")
            .fetch_one(pool)
            .await?;
        assert_eq!(saved, 1);
        db::query("DROP TABLE outside_fk").execute(pool).await?;
    }
    project.migration_command("apply").await?;
    pool.migrate(migrations, "check").await?;
    assert!(project.migration_command("revert").await.is_err());
    assert!(project.migration_command("plan-reverse").await.is_err());
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    path: &Path,
) -> Result<()> {
    let app = || base().model::<Line>();
    let with_parent = || app().model::<Office>();
    let old = with_parent().model::<Old>().project(path)?;
    let first = old.migrations().make()?.unwrap();
    let bytes = fs::read(&first)?;
    old.migration_command("apply").await?;
    let insert = if pool.dialect() == Dialect::MySql {
        "INSERT INTO obsolete_office () VALUES ()"
    } else {
        "INSERT INTO obsolete_office DEFAULT VALUES"
    };
    db::query(insert).execute(pool).await?;
    db::query("INSERT INTO surviving_stock(obsolete,location_id,units,sku) VALUES ('unused',1,10,'old'),('gone',1,7,'retired')").execute(pool).await?;
    db::query("INSERT INTO surviving_line(stock_id) VALUES (1)")
        .execute(pool)
        .await?;
    db::query("DELETE FROM surviving_stock WHERE id=2")
        .execute(pool)
        .await?;

    // A renamed reference retains the older InnoDB constraint symbol.
    let renamed = with_parent().model::<Renamed>().project(path)?;
    renamed
        .migrations()
        .make_with(&[Upgrade::rename::<Renamed>("location", "office")])?;
    renamed.migration_command("apply").await?;

    let shorter = with_parent().model::<Shorter>().project(path)?;
    apply_removal(pool, &shorter, Upgrade::drop_column::<Shorter>("obsolete")).await?;
    assert!(matches!(
        db::query("DELETE FROM obsolete_office WHERE id=1")
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));

    let detached = with_parent().model::<Detached>().project(path)?;
    apply_removal(pool, &detached, Upgrade::drop_column::<Detached>("office")).await?;
    let last = app().model::<Detached>().project(path)?;
    apply_removal(pool, &last, Upgrade::drop_table("store.Office")).await?;

    let row: (String, i64) = db::query_as("SELECT sku,units FROM surviving_stock JOIN surviving_line ON surviving_line.stock_id=surviving_stock.id").fetch_one(pool).await?;
    assert_eq!(row, ("old".into(), 10));
    db::query("INSERT INTO surviving_stock(units,sku) VALUES (22,'new')")
        .execute(pool)
        .await?;
    let next: i64 = db::query_scalar("SELECT id FROM surviving_stock WHERE sku='new'")
        .fetch_one(pool)
        .await?;
    assert!(next > 2);

    // Constraint replacement is independently reversible. A violated
    // replacement must leave the old rule and data intact.
    let current = register(base()).project(path)?;
    let draft = current.migrations().preview()?.unwrap();
    assert!(draft.reversible && draft.changes.len() == 2);
    current.migrations().make()?.unwrap();
    assert!(current.migration_command("apply").await.is_err());
    db::query("UPDATE surviving_stock SET units=20 WHERE sku='new'")
        .execute(pool)
        .await?;
    current.migration_command("apply").await?;
    let raise = || db::query("UPDATE surviving_stock SET units=22 WHERE sku='new'");
    assert!(matches!(
        raise().execute(pool).await.map_err(Error::from),
        Err(Error::Constraint)
    ));
    current.migration_command("revert").await?;
    raise().execute(pool).await?;
    db::query("UPDATE surviving_stock SET units=20 WHERE sku='new'")
        .execute(pool)
        .await?;
    current.migration_command("apply").await?;
    pool.migrate(current.migrations(), "check").await?;
    assert_eq!(fs::read(first)?, bytes);
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn removal_preserves_survivors_and_replays_cleanly() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};
    let dir = tempfile::tempdir()?;
    fs::create_dir(dir.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(dir.path(), 1, db::Open::Apply)
        .await?;
    exercise(&pool, &|| App::new("Inventory"), dir.path()).await?;
    pool.close().await;
    let app = register(App::new("Inventory")).project(dir.path())?;
    let mut fresh = SqliteConnection::connect("sqlite::memory:").await?;
    app.migrations().apply(&mut fresh).await?;
    app.migrations().check(&mut fresh).await?;
    assert!(
        sqlx::query("SELECT * FROM obsolete_office")
            .fetch_one(&mut fresh)
            .await
            .is_err()
    );
    sqlx::query("INSERT INTO surviving_stock(units,sku) VALUES (10,'retained')")
        .execute(&mut fresh)
        .await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn drop_cannot_leave_reusable_file_owners() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};

    let dir = tempfile::tempdir()?;
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    let base =
        Migrations::new(dir.path()).module("media", include_str!("../../../media/schema.sql"));
    let old = base.clone().model::<Office>();
    old.make()?;
    old.apply(&mut db).await?;
    sqlx::query("INSERT INTO obsolete_office DEFAULT VALUES")
        .execute(&mut db)
        .await?;
    sqlx::query("INSERT INTO nuages_media(id,status,expires_at) VALUES ('cover','linked',0)")
        .execute(&mut db)
        .await?;
    sqlx::query("INSERT INTO nuages_cover(owner_table,object_id,file_id) VALUES ('obsolete_office',1,'cover')")
        .execute(&mut db).await?;
    base.make_with(&[Upgrade::drop_table("store.Office")])?;
    let error = base.apply(&mut db).await.unwrap_err();
    assert!(matches!(error, Error::Schema(ref reason) if reason.contains("file owner")));
    base.status(&mut db).await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM obsolete_office")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(count, 1);
    sqlx::query("DELETE FROM nuages_cover")
        .execute(&mut db)
        .await?;
    base.apply(&mut db).await?;
    Ok(())
}
