//! Audit context is optional storage. Absence of a companion row means
//! that this writer did not capture context, never an inferred organization.
use crate::{
    Error, ObjectId, Result,
    db::{self, Conn, Dialect, Statement},
};
use serde::Serialize;

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE nuages_audit_scope (
    audit_id INTEGER PRIMARY KEY REFERENCES nuages_audit(id) ON DELETE RESTRICT,
    root_table TEXT,
    organization_key TEXT,
    CHECK ((root_table IS NULL AND organization_key IS NULL) OR
           (root_table IS NOT NULL AND length(root_table)>0 AND
            organization_key IS NOT NULL AND length(organization_key)>0))
) STRICT;
"#;

/// The organization selected for a successful operation, as recorded at
/// write time. No lookup of a possibly renamed or deleted root is needed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuditScope {
    /// Written before or without organization context tracking.
    Legacy,
    /// Context tracking was active and no organization was selected.
    Unscoped,
    /// A selected root table and its original positive integer or UUID key.
    Organization { table: String, key: ObjectId },
}

impl AuditScope {
    pub(super) async fn append(self, conn: &mut Conn, mut insert: Statement) -> Result<()> {
        let (root, key) = match self {
            Self::Legacy => {
                return match insert.execute(conn).await?.rows_affected() {
                    1 => Ok(()),
                    _ => Err(Error::Storage),
                };
            }
            Self::Unscoped => (None, None),
            Self::Organization { table, key } => (Some(table), Some(key.to_string())),
        };
        // Use the generated id from this exact INSERT and connection. The
        // request, action or version need not be unique across audit rows.
        let id = if conn.dialect() == Dialect::MySql {
            let saved = insert.execute(&mut *conn).await?;
            if saved.rows_affected() != 1 {
                return Err(Error::Storage);
            }
            saved.last_insert_id().ok_or(Error::Storage)?
        } else {
            insert.push(" RETURNING id");
            insert.scalar::<i64>().fetch_one(&mut *conn).await?
        };
        if id <= 0 {
            return Err(Error::Storage);
        }
        let saved = db::query(
            "INSERT INTO nuages_audit_scope(audit_id,root_table,organization_key) VALUES (?,?,?)",
        )
        .bind(id)
        .bind(root)
        .bind(key)
        .execute(conn)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(Error::Storage);
        }
        Ok(())
    }

    pub(super) fn read(id: Option<i64>, root: Option<String>, key: Option<String>) -> Result<Self> {
        match (id, root, key) {
            (None, None, None) => Ok(Self::Legacy),
            (Some(1..), None, None) => Ok(Self::Unscoped),
            (Some(1..), Some(table), Some(raw)) if !table.is_empty() => Ok(Self::Organization {
                table,
                key: raw.parse().map_err(|_| Error::Storage)?,
            }),
            _ => Err(Error::Storage),
        }
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::db;
    use crate::prelude::*;

    #[derive(Model)]
    #[model(name = "scope.Team", table = "scope_team")]
    struct Team {
        id: Key<Self>,
        label: String,
    }

    #[derive(Model)]
    #[model(name = "scope.Region", table = "scope_region")]
    struct Region {
        id: Key<Self>,
        label: String,
    }

    #[derive(Model)]
    #[model(name="scope.Request",table="scope_request",scope=team)]
    struct Request {
        id: Key<Self>,
        #[column(on_delete=Restrict)]
        team: Ref<Team>,
        approved: bool,
        version: Revision,
    }

    #[tokio::test]
    async fn failed_context_cancels_audit_outbox_and_business_changes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let project = App::new("Operations")
            .accounts(Accounts::username())
            .commands()
            .audit_scopes()
            .model::<Team>()
            .model::<Region>()
            .model::<Request>()
            .project(root.path())?;
        project.migrations().make()?;
        project.migration_command("apply").await?;
        let app = project.start().await?;
        let user = app
            .auth()?
            .create_user("operator", &UuidKey::<()>::new_v4()?.to_string())
            .await?
            .key_for::<User>()
            .unwrap();
        let mut tx = app.transaction().await?;
        let team = tx.insert(vec![Team::LABEL.set("A".into())]).await?.id;
        let region = tx.insert(vec![Region::LABEL.set("B".into())]).await?.id;
        assert_eq!(team.get(), region.get());
        tx.scope(team)?;
        let row = tx.insert(vec![Request::APPROVED.set(false)]).await?;
        tx.commit().await?;

        // The same numeric id under a different root does not confer access.
        let mut wrong = app.command(user).await?;
        wrong.scope(region)?;
        assert!(matches!(
            wrong
                .record(row.id, "approval", &["approved"], 1, true)
                .await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(wrong.commit().await, Err(Error::Storage)));

        // SQLite can skip an insert without reporting a driver error. Make
        // this happen only after one full audit and outbox write succeeded.
        db::query(
            "CREATE TRIGGER omit_context BEFORE INSERT ON nuages_audit_scope
             WHEN (SELECT action FROM nuages_audit WHERE id=NEW.audit_id)='approval'
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .execute(&app.state.pool)
        .await?;
        let mut cmd = app.command(user).await?;
        cmd.scope(team)?;
        let all = QuerySet::<Request>::new(Filter::all());
        let updated = cmd
            .update(
                &all,
                row.id,
                Some(row.version),
                vec![Request::APPROVED.set(true)],
            )
            .await?;
        cmd.record(row.id, "prepared", &[], updated.version.get(), true)
            .await?;
        assert!(matches!(
            cmd.record(
                row.id,
                "approval",
                &["approved"],
                updated.version.get(),
                true
            )
            .await,
            Err(Error::Storage)
        ));
        assert!(matches!(cmd.commit().await, Err(Error::Storage)));
        let mut verify = app.transaction().await?;
        verify.scope(team)?;
        let kept = verify.get(&all, row.id).await?;
        assert!(!kept.approved);
        assert_eq!(kept.version, row.version);
        verify.rollback().await?;
        assert!(app.audit_key(Request::NAME, row.id).await?.is_empty());
        assert!(!app.jobs().unwrap().deliver_one().await?);
        let count: i64 = db::query_scalar("SELECT COUNT(*) FROM nuages_audit_scope")
            .fetch_one(&app.state.pool)
            .await?;
        assert_eq!(count, 0);
        app.close().await;
        Ok(())
    }
}
