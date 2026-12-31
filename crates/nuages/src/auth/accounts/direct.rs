//! Individual grants use the same membership, invalidation and audit path as
//! ordinary groups. The reserved group can only ever belong to one account.
use super::{
    Actor, Auth, Change, Conn, Dialect, Error, Result, db, digest, group_column, lock_group,
};
use crate::{Context, Permission, Policy, data::Key, effects::Event};
use std::collections::BTreeSet;

const PREFIX: &str = "@nuages/staff/";
pub(crate) const MANAGE: &str = "nuages.manage_permissions";

pub(super) fn ordinary(group: &str) -> Result<()> {
    if group.starts_with(PREFIX) {
        return Err(Error::Invalid("reserved individual permission group"));
    }
    Ok(())
}

pub(crate) fn manager(actor: &Actor) -> bool {
    actor.is_staff() && actor.can(MANAGE)
}

fn group_name(id: i64) -> String {
    format!("{PREFIX}{id}")
}

/// Migration may only move a reserved grant for its sole original owner.
pub(super) async fn is_direct(conn: &mut Conn, group: &str) -> Result<bool> {
    let Some(value) = group.strip_prefix(PREFIX) else {
        return Ok(false);
    };
    let id = value.parse::<i64>().map_err(|_| Error::Constraint)?;
    if id <= 0 || group_name(id) != group {
        return Err(Error::Constraint);
    }
    check_owner(conn, group, id).await?;
    Ok(true)
}

async fn check_owner(conn: &mut Conn, group: &str, id: i64) -> Result<()> {
    // A legacy group using the reserved spelling must not turn into a
    // shared direct grant or import unrelated permissions on first use.
    let column = group_column(conn.dialect());
    let key = digest("group", group);
    let members = db::query_scalar::<i64>(format!(
        "SELECT user_id FROM nuages_membership WHERE {column}=?"
    ));
    let members = if conn.dialect() == Dialect::Sqlite {
        members.bind(group)
    } else {
        members.bind(key.as_slice())
    };
    let members = members.fetch_all(&mut *conn).await?;
    if members.iter().any(|member| *member != id) {
        return Err(Error::Constraint);
    }
    if members.is_empty() {
        let q = db::query_scalar::<String>(format!(
            "SELECT permission FROM nuages_permission WHERE {column}=? LIMIT 1"
        ));
        let q = if conn.dialect() == Dialect::Sqlite {
            q.bind(group)
        } else {
            q.bind(key.as_slice())
        };
        if q.fetch_optional(&mut *conn).await?.is_some() {
            return Err(Error::Constraint);
        }
    }
    Ok(())
}

pub(crate) struct Grants {
    pub direct: BTreeSet<String>,
    pub inherited: BTreeSet<String>,
}

impl Grants {
    pub fn selected(&self, model: &str) -> String {
        Permission::ALL
            .iter()
            .filter(|p| self.direct.contains(&p.key(model)))
            .map(|p| p.name())
            .collect::<Vec<_>>()
            .join(",")
    }

    async fn load(conn: &mut Conn, id: i64) -> Result<Self> {
        let column = group_column(conn.dialect());
        let group = group_name(id);
        let key = digest("group", &group);
        let mut result = Self {
            direct: BTreeSet::new(),
            inherited: BTreeSet::new(),
        };
        for (op, values) in [("=", &mut result.direct), ("<>", &mut result.inherited)] {
            let q = db::query_scalar::<String>(format!(
                "SELECT p.permission FROM nuages_membership m JOIN nuages_permission p ON p.{column}=m.{column}
                WHERE m.user_id=? AND m.{column} {op} ?"
            )).bind(id);
            let q = if conn.dialect() == Dialect::Sqlite {
                q.bind(&group)
            } else {
                q.bind(key.as_slice())
            };
            values.extend(q.fetch_all(&mut *conn).await?);
        }
        Ok(result)
    }
}

fn model_changes(
    model: &str,
    grants: &[Permission],
) -> Result<[(String, bool); Permission::ALL.len()]> {
    if !grants.is_empty() && !grants.contains(&Permission::View) {
        return Err(Error::field("view", "required"));
    }
    Ok(Permission::ALL.map(|p| (p.key(model), grants.contains(&p))))
}

impl Auth {
    /// Replace the direct permissions of one staff member for a model.
    /// Group grants are independent. An empty slice revokes direct access.
    /// The operation never promotes an account to staff.
    pub async fn set_model_permissions<M: crate::data::Model>(
        &self,
        id: i64,
        grants: &[Permission],
    ) -> Result<()> {
        self.check_staff_policy::<M, ()>()?;
        self.assign_model(id, M::NAME, grants, None).await
    }

    /// Apply direct grants using the policy marker selected by this host.
    /// A different type with the same model name cannot select the grant.
    pub async fn set_model_permissions_for<M: Policy<Site>, Site: 'static>(
        &self,
        id: i64,
        grants: &[Permission],
    ) -> Result<()> {
        self.check_staff_policy::<M, Site>()?;
        self.assign_model(id, M::NAME, grants, None).await
    }

    /// Delegate or revoke control of the staff permission screen. This is a
    /// trusted local operation and cannot be performed from that screen.
    pub async fn set_permission_manager(&self, id: i64, enabled: bool) -> Result<()> {
        let tx = self.pool.begin_write().await?;
        self.assign_direct(tx, id, &[(MANAGE.to_owned(), enabled)], None)
            .await
    }

    /// The only staff fixture path starts with a fresh insert. Reuse the
    /// normal account, audit and individual grant operations in one commit.
    pub(crate) async fn create_test_staff(
        &self,
        username: &str,
        password: &str,
        model: &str,
        grants: &[Permission],
    ) -> Result<(i64, crate::auth::AccountKey)> {
        let changes = model_changes(model, grants)?;
        let (mut tx, actor) = self
            .stage_user(username, password, None, "user.created")
            .await?;
        let promotion = self
            .change_on(&mut tx, actor.id, Change::Staff(true))
            .await?;
        self.assign_direct(tx, actor.id, &changes, None).await?;
        if let Some(event) = promotion {
            event.committed();
        }
        Ok((actor.id, actor.account_key()))
    }

    pub(crate) async fn staff_grants(&self, ctx: &Context, id: i64) -> Result<(Actor, Grants)> {
        let mut tx = ctx
            .state
            .transaction_for(crate::db::TxMode::Snapshot, None)
            .await?;
        let db = tx.connection_mut();
        let actor = self.reader_on(db, ctx.session()?).await?;
        if !manager(&actor) || actor.id == id {
            return Err(Error::Forbidden);
        }
        let target = self.actor_by_id(db, id).await?;
        if !target.is_staff() {
            return Err(Error::NotFound);
        }
        let grants = Grants::load(db, id).await?;
        tx.rollback().await?;
        Ok((target, grants))
    }

    pub(crate) async fn assign_model(
        &self,
        id: i64,
        model: &str,
        grants: &[Permission],
        editor: Option<(&Context, &str)>,
    ) -> Result<()> {
        let changes = model_changes(model, grants)?;
        self.assign_direct(
            self.pool.begin_write().await?,
            id,
            &changes,
            editor.map(|(ctx, previous)| (ctx, model, previous)),
        )
        .await
    }

    async fn assign_direct(
        &self,
        mut tx: db::Tx,
        id: i64,
        changes: &[(String, bool)],
        editor: Option<(&Context, &str, &str)>,
    ) -> Result<()> {
        let group = group_name(id);
        lock_group(&mut tx, &group).await?;

        // Take user locks in ID order even when two managers update each
        // other. Recheck both the credential and the target in this write.
        let mut users = vec![id];
        if let Some((ctx, _, _)) = editor {
            let actor = ctx.require_user()?;
            if actor.id == id {
                return Err(Error::Forbidden);
            }
            users.push(actor.id);
            users.sort_unstable();
        }
        for user in users {
            self.lock_active(&mut tx, user)
                .await?
                .ok_or(Error::NotFound)?;
        }
        if let Some((ctx, _, _)) = editor
            && !manager(&self.actor_on(&mut tx, ctx.session()?).await?)
        {
            return Err(Error::Forbidden);
        }
        if !self.actor_by_id(&mut tx, id).await?.is_staff() {
            return Err(Error::Invalid("select an active staff account first"));
        }

        check_owner(&mut tx, &group, id).await?;
        let current = Grants::load(&mut tx, id).await?;
        if let Some((_, model, previous)) = editor
            && current.selected(model) != previous
        {
            return Err(Error::StaleVersion);
        }
        let mut events = Vec::new();
        let mut changed = Vec::new();
        for (key, enabled) in changes {
            if current.direct.contains(key) == *enabled {
                continue;
            }
            if let Some(event) = self
                .users
                .permission_on(&mut tx, &group, key, *enabled, Some(id))
                .await?
            {
                events.push(event);
                changed.push(key.as_str());
            }
        }
        if !changed.is_empty() {
            if let Some(event) = self
                .change_on(&mut tx, id, Change::Membership(&group, true))
                .await?
            {
                events.push(event);
            }
            if let Some((ctx, _, _)) = editor {
                Event {
                    request_id: ctx.request_id(),
                    actor: ctx.require_user()?.id,
                    resource: "@staff/permissions",
                    id: crate::ObjectId::Integer(Key::new(id)?),
                    action: "change",
                    fields: &changed,
                    revision: None,
                }
                .record(&mut tx, true, false, ctx.state.audit_scope(None))
                .await?;
            }
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        for event in events {
            event.committed();
        }
        Ok(())
    }
}
