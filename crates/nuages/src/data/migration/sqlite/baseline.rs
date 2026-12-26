//! Compare SQLite's exact stored CREATE statements and recheck actual
//! rows, links, indexes and issuance state in the same transaction.
use super::super::{
    Historical,
    baseline::{self, Checked},
};
use super::{CREATE_HISTORY, Error, History, Result, ident, verify_references};
use crate::data::Kind;
use sqlx::{AssertSqlSafe, Connection, SqliteConnection};

impl History {
    pub(in crate::data::migration) async fn baseline_sqlite(
        &self,
        conn: &mut SqliteConnection,
        write: bool,
    ) -> Result<Checked> {
        let mut tx = if write {
            conn.begin_with("BEGIN IMMEDIATE").await?
        } else {
            conn.begin().await?
        };
        let (_, catalog) = self.inspect_catalog(&mut tx, false, true).await?;
        verify_references(&mut tx, &catalog).await?;
        let external: Vec<(String, String)> = sqlx::query_as(
            r#"SELECT DISTINCT child.name, fk."table" FROM main.sqlite_schema AS child,
               pragma_foreign_key_list(child.name, 'main') AS fk WHERE child.type='table'"#,
        )
        .fetch_all(&mut *tx)
        .await?;
        if external.iter().any(|(child, parent)| {
            !catalog.contains_key(child)
                && self
                    .latest
                    .models
                    .values()
                    .any(|table| table.name.eq_ignore_ascii_case(parent))
        }) {
            return Err(Error::Schema(
                "an external SQLite table references a baseline model".into(),
            ));
        }
        let labels = baseline::models(&self.latest);
        let rows = baseline::rows(
            Historical::sqlite(&mut tx, &self.latest, &labels),
            &self.latest,
        )
        .await?;
        for table in self.latest.models.values() {
            let sql = format!("PRAGMA main.integrity_check({})", ident(&table.name));
            let integrity: String = sqlx::query_scalar(AssertSqlSafe(sql))
                .fetch_one(&mut *tx)
                .await?;
            if integrity != "ok" {
                return Err(Error::Schema(format!(
                    "SQLite integrity check failed on {}",
                    table.name
                )));
            }
            if table.column("id")?.kind == Kind::Key {
                let counters: Vec<(String, String, Option<i64>)> = sqlx::query_as(
                    "SELECT name, typeof(seq), seq FROM main.sqlite_sequence WHERE name=? COLLATE NOCASE",
                )
                .bind(&table.name)
                .fetch_all(&mut *tx)
                .await?;
                let next = match counters.as_slice() {
                    [] => Some(1),
                    [(name, kind, Some(value))] if name == &table.name && kind == "integer" => {
                        value.checked_add(1)
                    }
                    _ => None,
                };
                rows.verify_next(&table.name, next)?;
            }
        }
        if write {
            sqlx::query(CREATE_HISTORY).execute(&mut *tx).await?;
            let (entry, checksum) = &self.entries[0];
            entry.record(&mut tx, checksum).await?;
            if self.applied(&mut tx, false).await? != 1 {
                return Err(Error::Internal);
            }
            tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        } else {
            tx.rollback().await?;
        }
        Ok(rows)
    }
}
