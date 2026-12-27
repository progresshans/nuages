use super::*;
use crate::data::{Key, Model};

#[derive(Model)]
#[model(name = "legacy.Flags", table = "legacy_flags")]
struct Flags {
    id: Key<Self>,
    active: bool,
    featured: Option<bool>,
}

#[derive(Model)]
#[model(name = "legacy.Quantity", table = "legacy_quantity")]
struct Quantity {
    id: Key<Self>,
    units: i64,
    boxes: Option<i64>,
}

pub(super) async fn exercise(pool: &Pool, project: &Project) -> Result<()> {
    match pool.dialect() {
        Dialect::Sqlite => {
            db::query("CREATE TABLE legacy_flags (id INTEGER PRIMARY KEY, active BOOL NOT NULL, featured BOOLEAN)")
                .execute(pool).await?;
            db::query("INSERT INTO legacy_flags VALUES (1,1,0), (2,0,NULL)")
                .execute(pool)
                .await?;
            let draft = project.inspect_db(&["legacy_flags"]).await?;
            assert!(draft.source.contains("pub active: bool"));
            assert!(draft.source.contains("pub featured: Option<bool>"));
            assert_eq!(
                draft.tables[0].columns[1].caution.unwrap().code,
                "boolean_values"
            );
            let flags = project.existing().model::<Flags>();
            let first = flags
                .read(async |tx| tx.one(&Flags::filter(|f| f.active)).await)
                .await?;
            assert_eq!((first.active, first.featured), (true, Some(false)));
            db::query("UPDATE legacy_flags SET active=2 WHERE id=1")
                .execute(pool)
                .await?;
            assert!(
                flags
                    .read(async |tx| tx.all(&Flags::query()).await)
                    .await
                    .is_err()
            );
        }
        Dialect::MySql => {
            db::query("CREATE TABLE legacy_quantity (id BIGINT PRIMARY KEY, units INT UNSIGNED NOT NULL, boxes TINYINT UNSIGNED)")
                .execute(pool).await?;
            db::query("INSERT INTO legacy_quantity VALUES (1,4294967295,255)")
                .execute(pool)
                .await?;
            let draft = project.inspect_db(&["legacy_quantity"]).await?;
            assert!(draft.source.contains("pub units: i64"));
            assert_eq!(
                draft.tables[0].columns[1].caution.unwrap().code,
                "unsigned_integer"
            );
            let quantity = project
                .existing()
                .model::<Quantity>()
                .read(async |tx| tx.one(&Quantity::filter(|q| q.units.gt(2147483647))).await)
                .await?;
            assert_eq!((quantity.units, quantity.boxes), (4294967295, Some(255)));
            db::query("ALTER TABLE legacy_quantity MODIFY units BIGINT UNSIGNED NOT NULL")
                .execute(pool)
                .await?;
            let draft = project.inspect_db(&["legacy_quantity"]).await?;
            assert_eq!(
                draft.tables[0].columns[1].issue.unwrap().code,
                "unsigned_range"
            );
            assert!(
                !project
                    .existing()
                    .partial::<Quantity>()
                    .compare()
                    .await?
                    .is_compatible()
            );
        }
        Dialect::Postgres => {
            db::query("CREATE TABLE legacy_flags (id BIGINT PRIMARY KEY, active BOOLEAN NOT NULL, featured BOOLEAN)")
                .execute(pool).await?;
            let draft = project.inspect_db(&["legacy_flags"]).await?;
            assert_eq!(
                draft.tables[0].columns[1].issue.unwrap().code,
                "native_boolean"
            );
            assert!(draft.source.is_empty());
            assert!(
                !project
                    .existing()
                    .model::<Flags>()
                    .compare()
                    .await?
                    .is_compatible()
            );
        }
    }
    Ok(())
}
