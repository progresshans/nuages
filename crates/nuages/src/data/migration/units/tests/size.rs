//! Bounds are checked as a group before the first ALTER or table rebuild.
use crate::{
    App, Decimal, Error, Result, UtcDateTime,
    data::{ColumnChange, MigrationChange, Model, Upgrade, UuidKey},
    db::{self, Pool},
};
use std::path::Path;

const PRIMARY: &str = "01cc09dc-b715-49fa-bc3e-5065dcc614a6";
const OTHER: &str = "023a99a0-35c6-4373-9de4-0d19a0cae238";

#[derive(Model)]
#[model(name = "limits.Offer", table = "limit_offer")]
struct Wide {
    id: UuidKey<Self>,
    #[column(default = "새")]
    label: Option<String>,
    #[column(max_len = 8)]
    note: String,
    cost: Decimal<6, 2>,
    starts: Option<UtcDateTime>,
}

#[derive(Model)]
#[model(name = "limits.Offer", table = "limit_offer")]
struct Limited {
    id: UuidKey<Self>,
    #[column(default = "새", max_len = 2)]
    label: Option<String>,
    #[column(max_len = 3)]
    note: String,
    cost: Decimal<5, 2>,
    starts: UtcDateTime,
}

pub(in crate::data::migration) fn register(base: App) -> App {
    base.model::<Wide>()
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    root: &Path,
) -> Result<()> {
    let wide = register(base()).project(root)?;
    let first = wide.migrations().make()?.unwrap();
    let bytes = std::fs::read(&first)?;
    wide.migration_command("apply").await?;
    db::query(
        "INSERT INTO limit_offer(id,label,note,cost,starts)
         VALUES (?, '가🪐 ', 'abc ', -100000, NULL), (?, NULL, 'abc', 99999, 0)",
    )
    .bind(PRIMARY)
    .bind(OTHER)
    .execute(pool)
    .await?;
    let limited = base().model::<Limited>().project(root)?;
    let edits = [
        Upgrade::narrow::<Limited>("label"),
        Upgrade::narrow::<Limited>("note"),
        Upgrade::precision::<Limited>("cost"),
        Upgrade::nullability::<Limited>("starts"),
    ];
    let migrations = limited.migrations();
    assert!(migrations.make().is_err());
    let preview = migrations.preview_with(&edits)?.unwrap();
    assert_eq!(preview.version, 3);
    assert!(!preview.reversible);
    assert_eq!(
        preview
            .changes
            .iter()
            .filter(|c| matches!(
                c,
                MigrationChange::AlterColumn {
                    change: ColumnChange::Narrow,
                    ..
                }
            ))
            .count(),
        2
    );
    assert!(preview.changes.iter().any(|c| matches!(
        c,
        MigrationChange::AlterColumn {
            change: ColumnChange::Precision,
            ..
        }
    )));
    let file = migrations.make_with(&edits)?.unwrap();
    let saved = std::fs::read(&file)?;
    let status = limited.migration_command("status").await?;
    for (field, fix) in [
        ("starts", "UPDATE limit_offer SET starts=-1 WHERE id=?"),
        ("label", "UPDATE limit_offer SET label='가🪐' WHERE id=?"),
        ("note", "UPDATE limit_offer SET note='abc' WHERE id=?"),
        ("cost", "UPDATE limit_offer SET cost=-99999 WHERE id=?"),
    ] {
        for command in ["plan", "apply"] {
            let Err(Error::Schema(message)) = limited.migration_command(command).await else {
                panic!("expected a constraint violation on {field}");
            };
            assert!(
                message.contains(&format!("limit_offer.{field}")),
                "{message}"
            );
            assert!(message.contains(PRIMARY), "{message}");
            assert!(
                !message.contains("가🪐")
                    && !message.contains("abc ")
                    && !message.contains("-100000")
            );
        }
        assert_eq!(limited.migration_command("status").await?, status);
        db::query(fix).bind(PRIMARY).execute(pool).await?;
    }
    limited.migration_command("plan").await?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != db::Dialect::Sqlite {
        // PostgreSQL rolls back all ALTERs. MySQL loses the connection
        // immediately after the first ALTER has committed.
        super::super::super::server::tests::interrupt_nullability(pool, migrations).await?;
        db::query("UPDATE limit_offer SET note='late' WHERE id=?")
            .bind(PRIMARY)
            .execute(pool)
            .await?;
        assert!(
            limited
                .migration_command("apply")
                .await
                .unwrap_err()
                .to_string()
                .contains(PRIMARY)
        );
        db::query("UPDATE limit_offer SET note='abc' WHERE id=?")
            .bind(PRIMARY)
            .execute(pool)
            .await?;
    }
    limited.migration_command("apply").await?;
    limited.migration_command("apply").await?;
    assert_eq!(std::fs::read(file)?, saved);
    let rows: Vec<(Option<String>, String, i64, i64)> =
        db::query_as("SELECT label,note,cost,starts FROM limit_offer ORDER BY id")
            .fetch_all(pool)
            .await?;
    assert_eq!(
        rows,
        [
            (Some("가🪐".into()), "abc".into(), -99999, -1),
            (None, "abc".into(), 99999, 0)
        ]
    );
    for sql in [
        "UPDATE limit_offer SET label='가🪐 '",
        "UPDATE limit_offer SET note='abc '",
        "UPDATE limit_offer SET cost=100000",
        "UPDATE limit_offer SET starts=NULL",
    ] {
        assert!(db::query(sql).execute(pool).await.is_err());
    }
    // Apply the existing default only to a later insert, never the old NULL.
    let fresh = "2b1ca24f-998d-409d-9003-0619ecb57838";
    db::query("INSERT INTO limit_offer(id,note,cost,starts) VALUES (?, 'new', 0, 0)")
        .bind(fresh)
        .execute(pool)
        .await?;
    let label: String = db::query_scalar("SELECT label FROM limit_offer WHERE id=?")
        .bind(fresh)
        .fetch_one(pool)
        .await?;
    assert_eq!(label, "새");
    assert!(limited.migration_command("revert").await.is_err());
    wide.migrations().make_with(&[
        Upgrade::widen::<Wide>("label"),
        Upgrade::widen::<Wide>("note"),
        Upgrade::precision::<Wide>("cost"),
        Upgrade::nullability::<Wide>("starts"),
    ])?;
    wide.migration_command("apply").await?;
    db::query(
        "UPDATE limit_offer SET label='longer',note='expanded',cost=-100000,starts=NULL WHERE id=?",
    )
    .bind(PRIMARY)
    .execute(pool)
    .await?;
    assert_eq!(std::fs::read(first)?, bytes);
    pool.migrate(wide.migrations(), "check").await?;
    Ok(())
}

#[test]
fn a_precision_change_never_reinterprets_the_same_units_at_a_different_scale() -> Result<()> {
    use crate::data::Migrations;
    #[derive(Model)]
    #[model(name = "limits.Quote", table = "limit_quote")]
    struct Original {
        id: UuidKey<Self>,
        amount: Decimal<7, 2>,
    }
    #[derive(Model)]
    #[model(name = "limits.Quote", table = "limit_quote")]
    struct Shifted {
        id: UuidKey<Self>,
        amount: Decimal<8, 3>,
    }
    let dir = tempfile::tempdir()?;
    Migrations::new(dir.path()).model::<Original>().make()?;
    let next = Migrations::new(dir.path()).model::<Shifted>();
    let edit = [Upgrade::precision::<Shifted>("amount")];
    assert!(
        next.preview_with(&edit)
            .unwrap_err()
            .to_string()
            .contains("scale")
    );
    assert!(next.make_with(&edit).is_err());
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn narrowing_checks_the_insert_default_before_authoring() -> Result<()> {
    use crate::data::Migrations;
    #[derive(Model)]
    #[model(name = "limits.Place", table = "limit_place")]
    struct Place {
        id: UuidKey<Self>,
        #[column(default = "서울")]
        city: String,
    }
    #[derive(Model)]
    #[model(name = "limits.Place", table = "limit_place")]
    struct Short {
        id: UuidKey<Self>,
        #[column(default = "서울", max_len = 1)]
        city: String,
    }
    let dir = tempfile::tempdir()?;
    Migrations::new(dir.path()).model::<Place>().make()?;
    let next = Migrations::new(dir.path()).model::<Short>();
    let edit = [Upgrade::narrow::<Short>("city")];
    assert!(
        next.preview_with(&edit)
            .unwrap_err()
            .to_string()
            .contains("default")
    );
    assert!(next.make_with(&edit).is_err());
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn repair_and_repeat_without_losing_rows_or_implicitly_filling_nulls() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(dir.path(), 1, db::Open::Apply)
        .await?;
    exercise(&pool, &|| App::new("Bounds"), dir.path()).await?;
    pool.close().await;
    Ok(())
}
