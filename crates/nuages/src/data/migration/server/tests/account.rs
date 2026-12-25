use super::{Dialect, Plan, Pool, Result};
use crate::data::Migrations;
use sqlx::AssertSqlSafe;

pub(in crate::data::migration) async fn interrupt(
    pool: &Pool,
    history: &Migrations,
    _correct: &str,
    _other: &str,
) -> Result<()> {
    let plan = Plan::compile(history.ready()?, pool.dialect())?;
    let batch = plan.batches.last().unwrap();
    match pool {
        #[cfg(feature = "sqlite")]
        Pool::Sqlite(_, _) => Err(crate::Error::Internal),
        #[cfg(feature = "postgres")]
        Pool::Postgres(pg, _) => {
            let mut tx = pg.begin().await?;
            for step in &batch.steps {
                if let Some((update, _)) = step.row_copy(Dialect::Postgres) {
                    sqlx::query(AssertSqlSafe(update)).execute(&mut *tx).await?;
                }
                sqlx::query(AssertSqlSafe(step.sql.as_str()))
                    .execute(&mut *tx)
                    .await?;
            }
            tx.rollback().await?;
            let original: i64 = sqlx::query_scalar("SELECT owner_id FROM switch_office")
                .fetch_one(pg)
                .await?;
            assert!(original > 0);
            Ok(())
        }
        #[cfg(feature = "mysql")]
        Pool::MySql(mysql, _) => {
            use super::super::mysql::{advance, catalog, execute_step};
            let mut conn = mysql.acquire().await?;
            let current = catalog(&mut conn, &plan).await?;
            sqlx::query("INSERT INTO nuages_migrations (id,checksum,ddl_checksum,status,completed_steps,catalog_checksum)
                         VALUES (?,?,?,'applying',0,?)")
                .bind(batch.id).bind(&batch.checksum).bind(&batch.ddl_checksum).bind(current.hash()?)
                .execute(&mut *conn).await?;
            drop(conn);
            for (index, step) in batch.steps.iter().enumerate() {
                let mut conn = mysql.acquire().await?;
                conn.close_on_drop();
                let current = catalog(&mut conn, &plan).await?;
                if index != 0 {
                    advance(&mut conn, batch.id, index, false, &current).await?;
                }
                if index + 1 == batch.steps.len() {
                    // The remap DML committed before the final ALTER. Another
                    // valid UUID must not silently replace the original owner.
                    let (copy, _) = step.row_copy(Dialect::MySql).unwrap();
                    sqlx::query(AssertSqlSafe(copy)).execute(&mut *conn).await?;
                    drop(conn);
                    sqlx::query("UPDATE switch_office SET owner_id=?")
                        .bind(_other)
                        .execute(mysql)
                        .await?;
                    assert!(matches!(
                        pool.migrate(history, "apply").await,
                        Err(crate::Error::Schema(_))
                    ));
                    let actual: String = sqlx::query_scalar("SELECT owner_id FROM switch_office")
                        .fetch_one(mysql)
                        .await?;
                    assert_eq!(actual, _other);
                    sqlx::query("UPDATE switch_office SET owner_id=?")
                        .bind(_correct)
                        .execute(mysql)
                        .await?;
                    conn = mysql.acquire().await?;
                    conn.close_on_drop();
                }
                execute_step(&mut conn, step, &current, &current.hash()?, batch.id, index).await?;
                drop(conn);
                // Lose the session between the implicit commit and the
                // journal update. The next connection must verify the prefix.
                let status = pool.migrate(history, "status").await?;
                assert!(status.contains(&format!("recorded={index}, observed={}/", index + 1)));
            }
            super::raw(
                pool,
                "CREATE INDEX unexpected_switch_index ON switch_office(owner_id)",
            )
            .await?;
            assert!(matches!(
                pool.migrate(history, "status").await,
                Err(crate::Error::Schema(_))
            ));
            super::raw(pool, "DROP INDEX unexpected_switch_index ON switch_office").await?;
            Ok(())
        }
    }
}
