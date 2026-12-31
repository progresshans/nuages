//! Read candidate positions here. The normal engine inspector still verifies
//! the complete journal, DDL, live catalog and constraints before execution.
//! A numbered history without a manifest issues no extra queries.
use super::{Error, History, Replacement, Result};

impl History {
    /// Use the first recorded migration to resume the same installation,
    /// including partially applied MySQL DDL. A later manifest can only
    /// affect databases without any journal rows.
    pub(in crate::data::migration) fn installed(
        mut self,
        mut rows: Vec<(i64, String)>,
    ) -> Result<Self> {
        let through = match rows.first() {
            Some((1, _)) if self.replacements.prefer => {
                return Err(Error::Schema(
                    "this database uses the original history. Use ordinary migrations apply".into(),
                ));
            }
            Some((1, _)) => return self.bind_apps(rows),
            Some((id, _)) => {
                usize::try_from(*id).map_err(|_| Error::Schema("invalid migration ID".into()))?
            }
            None if !self.replacements.prefer => return self.bind_apps(rows),
            None => self.squashes().next_back().ok_or(Error::Internal)?.0,
        };
        let Replacement { checksum, apps } =
            self.replacements.reviewed.remove(&through).ok_or_else(|| {
                Error::Schema(format!("missing reviewed squash ending at {through:06}"))
            })?;
        if let Some((id, observed)) = rows.first()
            && observed != &checksum
        {
            return Err(super::super::checksum_conflict(
                *id, "squash", observed, &checksum,
            ));
        }
        if !apps.is_empty() {
            self.graph
                .as_mut()
                .ok_or(Error::Internal)?
                .install_checkpoint(through, &apps, &mut rows);
            self.replacements.installed_apps = apps;
        }
        self.bind_apps(rows)?.compact(through, checksum)
    }

    #[cfg(feature = "sqlite")]
    pub(in crate::data::migration) async fn for_sqlite(
        self,
        conn: &mut sqlx::SqliteConnection,
    ) -> Result<Self> {
        for (entry, _) in &self.entries {
            entry.before.require_engine(crate::db::Dialect::Sqlite)?;
            entry.after.require_engine(crate::db::Dialect::Sqlite)?;
        }
        if self.replacements.reviewed.is_empty() && self.graph.is_none() {
            return Ok(self);
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
                   WHERE name='nuages_migrations' AND type='table')",
        )
        .fetch_one(&mut *conn)
        .await?;
        let rows = if exists {
            let query = if self.graph.is_some() {
                sqlx::query_as("SELECT id, checksum FROM main.nuages_migrations ORDER BY id")
            } else {
                sqlx::query_as(
                    "SELECT id, checksum FROM main.nuages_migrations ORDER BY id LIMIT 1",
                )
            };
            query.fetch_all(conn).await?
        } else {
            Vec::new()
        };
        self.installed(rows)
    }

    #[cfg(feature = "postgres")]
    pub(in crate::data::migration) async fn for_postgres(
        self,
        conn: &mut sqlx::PgConnection,
    ) -> Result<Self> {
        if self.replacements.reviewed.is_empty() && self.graph.is_none() {
            return Ok(self);
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pg_class t JOIN pg_namespace n ON n.oid=t.relnamespace
             WHERE n.nspname=current_schema() AND t.relname='nuages_migrations'
             AND t.relkind='r' AND pg_table_is_visible(t.oid))",
        )
        .fetch_one(&mut *conn)
        .await?;
        let rows = if exists {
            let query = if self.graph.is_some() {
                sqlx::query_as("SELECT id, checksum FROM nuages_migrations ORDER BY id")
            } else {
                sqlx::query_as("SELECT id, checksum FROM nuages_migrations ORDER BY id LIMIT 1")
            };
            query.fetch_all(conn).await?
        } else {
            Vec::new()
        };
        self.installed(rows)
    }

    #[cfg(feature = "mysql")]
    pub(in crate::data::migration) async fn for_mysql(
        self,
        conn: &mut sqlx::MySqlConnection,
    ) -> Result<Self> {
        if self.replacements.reviewed.is_empty() && self.graph.is_none() {
            return Ok(self);
        }
        let exists: i64 = sqlx::query_scalar(
            "SELECT CAST(EXISTS(SELECT 1 FROM information_schema.tables
             WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME='nuages_migrations'
             AND TABLE_TYPE='BASE TABLE' AND TABLE_COMMENT='nuages:history:1') AS SIGNED)",
        )
        .fetch_one(&mut *conn)
        .await?;
        let rows = if exists != 0 {
            let query = if self.graph.is_some() {
                sqlx::query_as("SELECT id, checksum FROM nuages_migrations ORDER BY id")
            } else {
                sqlx::query_as("SELECT id, checksum FROM nuages_migrations ORDER BY id LIMIT 1")
            };
            query.fetch_all(conn).await?
        } else {
            Vec::new()
        };
        self.installed(rows)
    }
}
