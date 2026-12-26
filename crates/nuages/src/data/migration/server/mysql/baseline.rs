//! Creating the InnoDB journal commits implicitly. Check before that DDL,
//! then recheck under data locks. A disconnect can leave an empty journal;
//! only an exact, still-empty one is resumable.
use super::super::super::{
    Historical, History, Schema,
    baseline::{self, Checked},
};
use super::{
    Catalog, Dialect, Error, MySqlConnection, Plan, Result, acquire, catalog, ident, inspect,
    next_key, record_applied, release, verify_references,
};
use crate::data::Kind;
use futures_util::TryStreamExt;
use sqlx::{AssertSqlSafe, Connection};

impl History {
    pub(in crate::data::migration) async fn baseline_mysql(
        self,
        conn: &mut MySqlConnection,
        reference: &mut MySqlConnection,
        write: bool,
    ) -> Result<Checked> {
        let schema = self.latest.clone();
        let plan = Plan::compile(self, Dialect::MySql)?;
        acquire(reference).await?;
        let result = async {
            let mut tx = reference.begin_with("START TRANSACTION READ ONLY").await?;
            let (state, expected) = inspect(&mut tx, &plan).await?;
            plan.check(&state)?;
            restrictions(&mut tx, &plan).await?;
            tx.rollback().await?;
            Ok(expected)
        }
        .await;
        let expected = release(reference, result).await?;

        acquire(conn).await?;
        let result = verify_and_register(conn, &plan, &schema, &expected, write).await;
        release(conn, result).await
    }
}

async fn verify_and_register(
    conn: &mut MySqlConnection,
    plan: &Plan,
    schema: &Schema,
    expected: &Catalog,
    write: bool,
) -> Result<Checked> {
    let mut tx = conn.begin_with("START TRANSACTION READ ONLY").await?;
    let current = catalog(&mut tx, plan).await?;
    let journal = current.has_history();
    current.matches_reference(plan, expected, journal)?;
    if journal
        && sqlx::query("SELECT id FROM nuages_migrations LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?
            .is_some()
    {
        return Err(Error::Schema(baseline::RECORDED.into()));
    }
    restrictions(&mut tx, plan).await?;
    let checked = validate(&mut tx, plan, schema, &current).await?;
    tx.rollback().await?;
    if !write {
        return Ok(checked);
    }
    if !journal {
        sqlx::query(AssertSqlSafe(plan.history_ddl()))
            .execute(&mut *conn)
            .await
            .map_err(|err| match err {
                sqlx::Error::Database(_) => {
                    Error::Schema("cannot create the baseline journal".into())
                }
                _ => Error::CommitUnknown,
            })?;
    }
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *conn)
        .await?;
    let mut tx = conn.begin().await?;
    if sqlx::query("SELECT id FROM nuages_migrations LIMIT 1 FOR UPDATE")
        .fetch_optional(&mut *tx)
        .await?
        .is_some()
    {
        return Err(Error::Schema(baseline::RECORDED.into()));
    }
    // Drain the clustered index without collecting it in memory. Under
    // REPEATABLE READ these locks also cover gaps, including empty tables.
    for table in schema.models.values() {
        let sql = format!(
            "SELECT id FROM {} FORCE INDEX (PRIMARY) ORDER BY id FOR SHARE",
            ident(&table.name)
        );
        let mut scan = sqlx::query(AssertSqlSafe(sql)).fetch(&mut *tx);
        while scan.try_next().await?.is_some() {}
    }
    let complete = catalog(&mut tx, plan).await?;
    complete.matches_reference(plan, expected, true)?;
    restrictions(&mut tx, plan).await?;
    let checked = validate(&mut tx, plan, schema, &complete).await?;
    record_applied(&mut tx, &plan.batches[0], &complete).await?;
    let (state, _) = inspect(&mut tx, plan).await?;
    plan.check(&state)?;
    tx.commit().await.map_err(|_| Error::CommitUnknown)?;
    Ok(checked)
}

// INFORMATION_SCHEMA.TRIGGERS can look empty without privileges. Require
// proof of visibility rather than certifying an unverifiable target.
async fn restrictions(conn: &mut MySqlConnection, plan: &Plan) -> Result<()> {
    let visible: i64 = sqlx::query_scalar(
        "SELECT CAST(EXISTS (
            SELECT 1 FROM (
              SELECT GRANTEE FROM information_schema.user_privileges WHERE PRIVILEGE_TYPE='TRIGGER'
              UNION ALL
              SELECT GRANTEE FROM information_schema.schema_privileges
                 WHERE TABLE_SCHEMA=DATABASE() AND PRIVILEGE_TYPE='TRIGGER'
            ) AS privileges
            WHERE GRANTEE=CONCAT(QUOTE(SUBSTRING_INDEX(CURRENT_USER(), '@', 1)), '@',
                                QUOTE(SUBSTRING_INDEX(CURRENT_USER(), '@', -1)))
        ) AS SIGNED)",
    )
    .fetch_one(&mut *conn)
    .await?;
    if visible != 1 {
        return Err(Error::Schema(
            "cannot confirm MySQL trigger visibility for this database".into(),
        ));
    }
    let outside: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT DISTINCT REFERENCED_TABLE_NAME,TABLE_NAME,CAST(TABLE_SCHEMA=DATABASE() AS SIGNED)
            FROM information_schema.key_column_usage WHERE REFERENCED_TABLE_SCHEMA=DATABASE()",
    )
    .fetch_all(&mut *conn)
    .await?;
    if outside.iter().any(|(parent, child, local)| {
        plan.tables.contains(parent) && (*local != 1 || !plan.tables.contains(child))
    }) {
        return Err(Error::Schema(
            "an external table references a MySQL baseline model".into(),
        ));
    }
    Ok(())
}

async fn validate(
    conn: &mut MySqlConnection,
    plan: &Plan,
    schema: &Schema,
    current: &Catalog,
) -> Result<Checked> {
    verify_references(conn, plan, current).await?;
    let labels = baseline::models(schema);
    let checked = baseline::rows(Historical::mysql(conn, schema, &labels), schema).await?;
    for table in schema.models.values() {
        if table.column("id")?.kind == Kind::Key {
            checked.verify_next(&table.name, Some(next_key(conn, &table.name).await?))?;
        }
        for condition in &table.checks {
            let sql = format!(
                "SELECT 1 FROM {} WHERE NOT ({}) LIMIT 1",
                ident(&table.name),
                condition.sql()
            );
            if sqlx::query(AssertSqlSafe(sql))
                .fetch_optional(&mut *conn)
                .await?
                .is_some()
            {
                return Err(Error::Schema(format!(
                    "existing rows violate a check on {}",
                    table.name
                )));
            }
        }
    }
    Ok(checked)
}
