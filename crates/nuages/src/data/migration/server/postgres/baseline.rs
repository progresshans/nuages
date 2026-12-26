//! The reference and target have separate, scoped connections. The reference
//! is read-only. One transaction locks, verifies and journals the target.
use super::super::super::{
    Historical, History, Schema,
    baseline::{self, Checked},
    foreign::Link,
    schema::ident,
};
use super::{Dialect, Error, PgConnection, Plan, Result, catalog, inspect, lock, record_applied};
use crate::data::Kind;
use sqlx::{AssertSqlSafe, Connection};

impl History {
    pub(in crate::data::migration) async fn baseline_pg(
        self,
        conn: &mut PgConnection,
        reference: &mut PgConnection,
        write: bool,
    ) -> Result<Checked> {
        let schema = self.latest.clone();
        let plan = Plan::compile(self, Dialect::Postgres)?;
        let read = "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY";
        let mut source = reference.begin_with(read).await?;
        lock(&mut source, false).await?;
        plan.check(&inspect(&mut source, &plan).await?)?;
        restrictions(&mut source, &plan).await?;
        let expected = catalog(&mut source, &plan, 1).await?;
        source.rollback().await?;

        let mut tx = if write {
            conn.begin().await?
        } else {
            conn.begin_with(read).await?
        };
        lock(&mut tx, write).await?;
        let current = catalog(&mut tx, &plan, 0).await?;
        if current.has_history() {
            return Err(Error::Schema(baseline::RECORDED.into()));
        }
        current.matches_reference(&plan, &expected, false)?;
        if write {
            let tables = schema
                .models
                .values()
                .map(|t| ident(&t.name))
                .collect::<Vec<_>>()
                .join(", ");
            sqlx::query(AssertSqlSafe(format!("LOCK TABLE {tables} IN SHARE MODE")))
                .execute(&mut *tx)
                .await?;
            // A user DDL may have waited ahead of our lock.
            catalog(&mut tx, &plan, 0)
                .await?
                .matches_reference(&plan, &expected, false)?;
        }
        restrictions(&mut tx, &plan).await?;
        let rows = validate(&mut tx, &schema).await?;
        if write {
            sqlx::query(AssertSqlSafe(plan.history_ddl()))
                .execute(&mut *tx)
                .await?;
            let complete = catalog(&mut tx, &plan, 1).await?;
            complete.matches_reference(&plan, &expected, true)?;
            record_applied(&mut tx, &plan.batches[0], &complete).await?;
            plan.check(&inspect(&mut tx, &plan).await?)?;
            tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        } else {
            tx.rollback().await?;
        }
        Ok(rows)
    }
}

// The ordinary catalog intentionally excludes internal FK triggers.
// Do not adopt disabled enforcement, inheritance, rules, or outside children.
async fn restrictions(conn: &mut PgConnection, plan: &Plan) -> Result<()> {
    let unsupported:bool=sqlx::query_scalar(
        "WITH managed AS (
            SELECT t.* FROM pg_class t JOIN pg_namespace n ON t.relnamespace=n.oid
             WHERE n.nspname=current_schema() AND t.relname::text=ANY($1))
         SELECT current_setting('server_version_num')::int < 120000 OR current_setting('server_encoding')<>'UTF8'
            OR EXISTS (SELECT 1 FROM managed WHERE relispartition OR relhasrules OR relrowsecurity)
            OR EXISTS (SELECT 1 FROM pg_inherits WHERE inhrelid IN (SELECT oid FROM managed)
                       OR inhparent IN (SELECT oid FROM managed))
            OR EXISTS (SELECT 1 FROM pg_trigger WHERE tgrelid IN (SELECT oid FROM managed)
                       AND (NOT tgisinternal OR tgenabled <> 'O'))
            OR EXISTS (SELECT 1 FROM pg_constraint WHERE contype='f' AND confrelid IN (SELECT oid FROM managed)
                       AND conrelid NOT IN (SELECT oid FROM managed))"
    ).bind(plan.tables.iter().cloned().collect::<Vec<_>>()).fetch_one(conn).await?;
    if unsupported {
        return Err(Error::Schema(
            "unsupported PostgreSQL baseline environment, dependency or constraint enforcement"
                .into(),
        ));
    }
    Ok(())
}

async fn validate(conn: &mut PgConnection, schema: &Schema) -> Result<Checked> {
    let labels = baseline::models(schema);
    let rows = baseline::rows(Historical::postgres(conn, schema, &labels), schema).await?;
    for table in schema.models.values() {
        for field in table.columns.iter().filter(|c| c.kind.is_ref()) {
            let link = Link::new(schema, table, field, true)?;
            let orphan = sqlx::query(AssertSqlSafe(link.probe()))
                .fetch_optional(&mut *conn)
                .await?;
            link.verify(orphan.map(crate::db::Row::Postgres))?;
        }
        if table.column("id")?.kind == Kind::Key {
            // Read the owned identity sequence, never call nextval or setval.
            let (namespace, sequence):(String,String) = sqlx::query_as(
                "SELECT ns.nspname::text, s.relname::text FROM pg_class s
                 JOIN pg_namespace ns ON s.relnamespace=ns.oid
                 WHERE s.oid=pg_get_serial_sequence(quote_ident($1), 'id')::regclass AND s.relkind='S'"
            ).bind(&table.name).fetch_one(&mut *conn).await?;
            let query = format!(
                "SELECT last_value, is_called FROM {}.{}",
                ident(&namespace),
                ident(&sequence)
            );
            let (last, called): (i64, bool) = sqlx::query_as(AssertSqlSafe(query))
                .fetch_one(&mut *conn)
                .await?;
            rows.verify_next(&table.name, last.checked_add(i64::from(called)))?;
        }
    }
    Ok(rows)
}
