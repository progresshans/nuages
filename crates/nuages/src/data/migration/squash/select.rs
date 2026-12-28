//! Read candidate positions here. The normal engine inspector still verifies
//! the complete journal, DDL, live catalog and constraints before execution.
//! A numbered history without a manifest issues no extra queries.
use super::{History, Result};

impl History {
    fn installed_apps(self, mut rows: Vec<(i64, String)>) -> Result<Self> {
        let first = rows.first().map(|row| row.0);
        if let Some(graph) = &self.graph {
            rows.retain(|(id, _)| *id > graph.base as i64);
        }
        self.bind_apps(rows)?.select(first)
    }

    #[cfg(feature = "sqlite")]
    pub(in crate::data::migration) async fn for_sqlite(
        self,
        conn: &mut sqlx::SqliteConnection,
    ) -> Result<Self> {
        if self.replacements.checksums.is_empty() && self.graph.is_none() {
            return Ok(self);
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
                   WHERE name='nuages_migrations' AND type='table')",
        )
        .fetch_one(&mut *conn)
        .await?;
        if self.graph.is_some() {
            let rows = if exists {
                sqlx::query_as("SELECT id, checksum FROM main.nuages_migrations ORDER BY id")
                    .fetch_all(conn)
                    .await?
            } else {
                Vec::new()
            };
            return self.installed_apps(rows);
        }
        let first = if exists {
            sqlx::query_scalar("SELECT id FROM main.nuages_migrations ORDER BY id LIMIT 1")
                .fetch_optional(conn)
                .await?
        } else {
            None
        };
        self.select(first)
    }

    #[cfg(feature = "postgres")]
    pub(in crate::data::migration) async fn for_postgres(
        self,
        conn: &mut sqlx::PgConnection,
    ) -> Result<Self> {
        if self.replacements.checksums.is_empty() && self.graph.is_none() {
            return Ok(self);
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pg_class t JOIN pg_namespace n ON n.oid=t.relnamespace
             WHERE n.nspname=current_schema() AND t.relname='nuages_migrations'
             AND t.relkind='r' AND pg_table_is_visible(t.oid))",
        )
        .fetch_one(&mut *conn)
        .await?;
        if self.graph.is_some() {
            let rows = if exists {
                sqlx::query_as("SELECT id, checksum FROM nuages_migrations ORDER BY id")
                    .fetch_all(conn)
                    .await?
            } else {
                Vec::new()
            };
            return self.installed_apps(rows);
        }
        let first = if exists {
            sqlx::query_scalar("SELECT id FROM nuages_migrations ORDER BY id LIMIT 1")
                .fetch_optional(conn)
                .await?
        } else {
            None
        };
        self.select(first)
    }

    #[cfg(feature = "mysql")]
    pub(in crate::data::migration) async fn for_mysql(
        self,
        conn: &mut sqlx::MySqlConnection,
    ) -> Result<Self> {
        if self.replacements.checksums.is_empty() && self.graph.is_none() {
            return Ok(self);
        }
        let exists: i64 = sqlx::query_scalar(
            "SELECT CAST(EXISTS(SELECT 1 FROM information_schema.tables
             WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME='nuages_migrations'
             AND TABLE_TYPE='BASE TABLE' AND TABLE_COMMENT='nuages:history:1') AS SIGNED)",
        )
        .fetch_one(&mut *conn)
        .await?;
        if self.graph.is_some() {
            let rows = if exists != 0 {
                sqlx::query_as("SELECT id, checksum FROM nuages_migrations ORDER BY id")
                    .fetch_all(conn)
                    .await?
            } else {
                Vec::new()
            };
            return self.installed_apps(rows);
        }
        let first = if exists != 0 {
            sqlx::query_scalar("SELECT id FROM nuages_migrations ORDER BY id LIMIT 1")
                .fetch_optional(conn)
                .await?
        } else {
            None
        };
        self.select(first)
    }
}
