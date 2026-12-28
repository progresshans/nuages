use super::{Actor, Auth, Conn, Dialect, Error, Result, db, digest, random_bytes};

pub(crate) mod direct;
mod grants;

/// The immutable SQLite history stores exact group names directly. The server
/// tables index their fixed-size keys, so group names need no prefix limits.
pub(super) fn group_column(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Sqlite => "group_name",
        _ => "group_key",
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && !name.chars().any(char::is_control)
}

fn lookup_key(field: &str, value: &str) -> Vec<u8> {
    digest(field, &value.to_ascii_lowercase()).to_vec()
}

// Carry only the independent audit id and the framework's action label to
// the transaction owner. An uncommitted receipt must not emit an event.
pub(super) struct SecurityChange {
    operation_id: String,
    action: &'static str,
}
impl SecurityChange {
    pub(super) fn committed(self) {
        crate::operations::log::account_change(&self.operation_id, self.action);
    }
}

/// Trusted local changes are recorded by target and action. There is no
/// authenticated human operator for a local command. Never persist credentials,
/// mail addresses, recovery tokens or request payloads here.
pub(super) async fn audit(
    conn: &mut Conn,
    id: Option<i64>,
    group: Option<&str>,
    permission: Option<&str>,
    action: &'static str,
) -> Result<SecurityChange> {
    let operation_id = hex::encode(random_bytes::<16>()?);
    db::query(format!(
        "INSERT INTO nuages_account_audit (operation_id, user_id, group_name, permission, action, created_at)
         VALUES (?, ?, ?, ?, ?, {})", conn.dialect().now(),
    ))
    .bind(&operation_id)
    .bind(id)
    .bind(group)
    .bind(permission)
    .bind(action)
    .execute(conn)
    .await?;
    Ok(SecurityChange {
        operation_id,
        action,
    })
}

impl Auth {
    /// Always compare the actual name, even after a successful server index
    /// lookup. NOCASE folds ASCII only. Preserve all other Unicode scalars.
    pub(super) async fn lookup_id(
        &self,
        conn: &mut Conn,
        name: &str,
        lock: bool,
    ) -> Result<Option<i64>> {
        if !valid_name(name) {
            return Ok(None);
        }
        self.lookup(conn, name, lock, false).await
    }

    pub(super) async fn login_id(
        &self,
        conn: &mut Conn,
        name: &str,
        lock: bool,
    ) -> Result<Option<i64>> {
        if !self.config.email_login() {
            return self.lookup_id(conn, name, lock).await;
        }
        if super::email::canonical(name).is_err() {
            return Ok(None);
        }
        self.lookup(conn, name, lock, true).await
    }

    /// Match a verified address independently of the current login field.
    /// Suspended accounts keep their claim to the same unique address.
    pub(super) async fn email_owner_on(
        &self,
        conn: &mut Conn,
        canonical: &str,
    ) -> Result<Option<i64>> {
        self.lookup(conn, canonical, false, true).await
    }

    async fn lookup(
        &self,
        conn: &mut Conn,
        name: &str,
        lock: bool,
        email: bool,
    ) -> Result<Option<i64>> {
        let dialect = conn.dialect();
        let (actual, index, purpose) = if email {
            ("verified_email", "email_key", "email")
        } else {
            ("username", "username_key", "username")
        };
        let column = if dialect == Dialect::Sqlite {
            actual
        } else {
            index
        };
        let suffix = if lock { dialect.for_update() } else { "" };
        let query = db::query_as::<(i64, String)>(format!(
            "SELECT id, {actual} FROM {} WHERE {column} = ?{suffix}",
            self.users.name()
        ));
        let query = if dialect == Dialect::Sqlite {
            query.bind(name)
        } else {
            query.bind(lookup_key(purpose, name))
        };
        Ok(query
            .fetch_optional(conn)
            .await?
            .and_then(|(id, stored)| stored.eq_ignore_ascii_case(name).then_some(id)))
    }

    /// Recheck an active background recipient in the caller's read snapshot.
    #[cfg(feature = "files")]
    pub(crate) async fn active_recipient(&self, conn: &mut Conn, id: i64) -> Result<Actor> {
        self.active_version(conn, id, false)
            .await?
            .ok_or(Error::NotFound)?;
        self.actor_by_id(conn, id).await
    }

    pub(crate) async fn command_actor(
        &self,
        conn: &mut Conn,
        id: i64,
        write: bool,
    ) -> Result<Actor> {
        self.active_version(conn, id, write)
            .await?
            .ok_or(Error::LoginRequired)?;
        self.actor_by_id(conn, id).await
    }

    pub(crate) async fn actor_by_id(&self, conn: &mut Conn, id: i64) -> Result<Actor> {
        let group = group_column(conn.dialect());
        let rows = db::query_as::<(String, bool, Option<String>)>(format!(
            "SELECT u.username, u.staff, p.permission
             FROM {} u
             LEFT JOIN nuages_membership m ON m.user_id = u.id
             LEFT JOIN nuages_permission p ON p.{group} = m.{group}
             WHERE u.id = ?",
            self.users.name()
        ))
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        let (username, staff, _) = rows.first().ok_or(Error::NotFound)?;
        self.actor(
            conn,
            id,
            username.clone(),
            *staff,
            rows.into_iter().filter_map(|row| row.2).collect(),
        )
        .await
    }

    /// Every write requiring an actor, including a login following a slow
    /// password check, locks this user before any session or recovery row.
    pub(crate) async fn lock_active(&self, conn: &mut Conn, id: i64) -> Result<Option<i64>> {
        self.active_version(conn, id, true).await
    }

    async fn active_version(&self, conn: &mut Conn, id: i64, lock: bool) -> Result<Option<i64>> {
        Ok(db::query_scalar::<i64>(format!(
            "SELECT auth_version FROM {} WHERE id = ? AND active = 1{}",
            self.users.name(),
            if lock {
                conn.dialect().for_update()
            } else {
                ""
            },
        ))
        .bind(id)
        .fetch_optional(conn)
        .await?)
    }

    /// Bump the login generation even when there are no sessions yet. This also
    /// prevents an in-flight authentication from racing a security change.
    pub(super) async fn invalidate(&self, conn: &mut Conn, id: i64) -> Result<()> {
        let row = db::query(
            self.users
                .sql("UPDATE nuages_user SET auth_version = auth_version + 1 WHERE id = ?"),
        )
        .bind(id)
        .execute(&mut *conn)
        .await?;
        if row.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        db::query("DELETE FROM nuages_session WHERE user_id = ?")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        db::query("DELETE FROM nuages_reset WHERE user_id = ?")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        if self.config.email_login() {
            self.cancel_email_change(conn, id).await?;
        }
        Ok(())
    }

    /// Public signup accepts no staff, group, email or authorization fields.
    /// The browser still needs to log in separately after signup.
    pub async fn signup(
        &self,
        username: &str,
        password: &str,
        password_confirm: &str,
    ) -> Result<Actor> {
        self.signup_inner(username, password, password_confirm, None)
            .await
    }

    pub(crate) async fn signup_for(
        &self,
        username: &str,
        password: &str,
        password_confirm: &str,
        ctx: &crate::Context,
        fields: &crate::input::Fields,
    ) -> Result<Actor> {
        self.signup_inner(username, password, password_confirm, Some((ctx, fields)))
            .await
    }

    async fn signup_inner(
        &self,
        username: &str,
        password: &str,
        password_confirm: &str,
        input: Option<(&crate::Context, &crate::input::Fields)>,
    ) -> Result<Actor> {
        if !self.config.signup_enabled() || self.config.email_login() {
            return Err(Error::Forbidden);
        }
        let confirmation = self
            .config
            .confirmation_required()
            .then_some(password_confirm);
        let profile = self.prepare_profile(input)?;
        self.create(username, password, confirmation, "signup", profile)
            .await
    }

    /// Provision an ordinary account from a trusted local command, including
    /// in installations where public signup is disabled.
    pub async fn create_user(&self, username: &str, password: &str) -> Result<Actor> {
        self.create(username, password, None, "user.created", None)
            .await
    }

    async fn create(
        &self,
        username: &str,
        password: &str,
        confirmation: Option<&str>,
        action: &'static str,
        profile: Option<super::profile::Submission<'_>>,
    ) -> Result<Actor> {
        let (tx, actor) = self
            .stage_user(username, password, confirmation, action)
            .await?;
        super::profile::finish(tx, &actor, profile).await?;
        Ok(actor)
    }

    // Hash before taking a lease. The caller completes the profile or
    // fixture grants in this transaction, never by reopening an account.
    async fn stage_user(
        &self,
        username: &str,
        password: &str,
        confirmation: Option<&str>,
        action: &'static str,
    ) -> Result<(db::Tx, Actor)> {
        let username = (self.config.identifier)(username);
        if !valid_name(&username) || (self.config.email_login() && username.contains('@')) {
            return Err(Error::field("username", "invalid_username"));
        }
        self.config.check_password(password, confirmation)?;
        let hash = self.passwords.hash(password).await?;
        let mut tx = self.pool.begin_write().await?;
        let actor = self.insert_user(&mut tx, username, hash, action).await?;
        Ok((tx, actor))
    }

    pub(super) async fn insert_user(
        &self,
        conn: &mut Conn,
        username: String,
        hash: String,
        action: &'static str,
    ) -> Result<Actor> {
        let dialect = conn.dialect();
        let insert = match dialect {
            Dialect::Sqlite => {
                "INSERT INTO nuages_user (username, password_hash) VALUES (?, ?) RETURNING id"
            }
            Dialect::Postgres => {
                "INSERT INTO nuages_user (username, password_hash, username_key) VALUES (?, ?, ?) RETURNING id"
            }
            Dialect::MySql => {
                "INSERT INTO nuages_user (username, password_hash, username_key) VALUES (?, ?, ?)"
            }
        };
        let mut statement = db::query(self.users.sql(insert)).bind(&username).bind(hash);
        if dialect != Dialect::Sqlite {
            statement = statement.bind(lookup_key("username", &username));
        }
        let id = if dialect == Dialect::MySql {
            statement
                .execute(&mut *conn)
                .await?
                .last_insert_id()
                .ok_or(Error::Storage)?
        } else {
            statement.scalar::<i64>().fetch_one(&mut *conn).await?
        };
        if let Some(identity) = self.config.identity {
            identity
                .insert(conn, std::iter::once((id, username.as_str())))
                .await?;
        }
        let actor = self
            .actor(conn, id, username, false, Default::default())
            .await?;
        audit(conn, Some(id), None, None, action).await?;
        Ok(actor)
    }

    /// Local lookup also finds suspended users, so operators can reactivate
    /// them. For authorization always use the authenticated session instead.
    pub async fn find_user(&self, username: &str) -> Result<Actor> {
        let mut conn = self.pool.acquire().await?;
        let name = (self.config.identifier)(username);
        let id = self
            .lookup_id(&mut conn, &name, false)
            .await?
            .ok_or(Error::NotFound)?;
        self.actor_by_id(&mut conn, id).await
    }

    pub async fn revoke_all(&self, id: i64) -> Result<()> {
        let mut tx = self.pool.begin_write().await?;
        self.invalidate(&mut tx, id).await?;
        let event = audit(&mut tx, Some(id), None, None, "sessions.revoked").await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(())
    }

    pub async fn set_staff(&self, id: i64, staff: bool) -> Result<()> {
        self.account_change(id, Change::Staff(staff)).await
    }

    pub async fn set_active(&self, id: i64, active: bool) -> Result<()> {
        self.account_change(id, Change::Active(active)).await
    }

    /// Local provisioning only. The caller must have already verified address
    /// ownership independently. No public request can nominate a recipient.
    pub async fn set_verified_email(&self, id: i64, email: &str) -> Result<()> {
        let address = self.provisioned_email(email)?;
        self.account_change(id, Change::VerifiedEmail(Some(&address)))
            .await
    }

    fn provisioned_email<'a>(&self, email: &'a str) -> Result<std::borrow::Cow<'a, str>> {
        if self.config.email_login() {
            return Ok(super::email::canonical(email)?.into());
        }
        let Some((local, domain)) = email.split_once('@') else {
            return Err(Error::field("email", "invalid_email"));
        };
        if (matches!(self.mailbox, Some(super::Mailbox::Mailer { .. }))
            && !crate::mail::valid_address(email))
            || !valid_name(email)
            || local.is_empty()
            || domain.is_empty()
            || domain.contains('@')
            || email.chars().any(char::is_whitespace)
        {
            return Err(Error::field("email", "invalid_email"));
        }
        Ok(email.into())
    }

    // Only TestApp exposes this operation. Start with a fresh insert and
    // use the normal address validation, uniqueness, audit and revocation
    // paths in that same transaction.
    #[cfg(feature = "sqlite")]
    pub(crate) async fn create_test_verified(
        &self,
        username: &str,
        password: &str,
        email: &str,
    ) -> Result<(i64, super::AccountKey)> {
        let address = self.provisioned_email(email)?;
        let (mut tx, actor) = self
            .stage_user(username, password, None, "user.created")
            .await?;
        let event = self.bind_verified(&mut tx, actor.id, &address).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        if let Some(event) = event {
            event.committed();
        }
        Ok((actor.id, actor.account_key()))
    }

    pub async fn clear_verified_email(&self, id: i64) -> Result<()> {
        self.account_change(id, Change::VerifiedEmail(None)).await
    }

    pub(super) async fn bind_verified(
        &self,
        conn: &mut Conn,
        id: i64,
        address: &str,
    ) -> Result<Option<SecurityChange>> {
        self.change_on(conn, id, Change::VerifiedEmail(Some(address)))
            .await
    }

    pub async fn set_membership(&self, id: i64, group: &str, member: bool) -> Result<()> {
        direct::ordinary(group)?;
        self.account_change(id, Change::Membership(group, member))
            .await
    }

    /// A local administrative command grants staff status, membership and
    /// a group permission as one operation. Every changed grant is audited.
    pub async fn provision_staff(&self, id: i64, group: &str, permission: &str) -> Result<()> {
        direct::ordinary(group)?;
        let mut tx = self.pool.begin_write().await?;
        let changes = [
            self.users
                .permission_on(&mut tx, group, permission, true, Some(id))
                .await?,
            self.change_on(&mut tx, id, Change::Staff(true)).await?,
            self.change_on(&mut tx, id, Change::Membership(group, true))
                .await?,
        ];
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        for change in changes.into_iter().flatten() {
            change.committed();
        }
        Ok(())
    }

    async fn account_change(&self, id: i64, change: Change<'_>) -> Result<()> {
        let mut tx = self.pool.begin_write().await?;
        if let Change::Membership(group, _) = &change {
            lock_group(&mut tx, group).await?;
        }
        let event = self.change_on(&mut tx, id, change).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        if let Some(event) = event {
            event.committed();
        }
        Ok(())
    }

    async fn change_on(
        &self,
        conn: &mut Conn,
        id: i64,
        change: Change<'_>,
    ) -> Result<Option<SecurityChange>> {
        let dialect = conn.dialect();
        let (staff, active, email) = db::query_as::<(bool, bool, Option<String>)>(format!(
            "SELECT staff, active, verified_email FROM {} WHERE id = ?{}",
            self.users.name(),
            dialect.for_update(),
        ))
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
        // When staff must sign in locally, a social-only account would
        // lose its last login method as soon as this transaction committed.
        if matches!(change, Change::Staff(true))
            && !staff
            && self.config.staff_mfa_enabled()
            && !self.local_login_on(conn, id).await?
        {
            return Err(Error::Conflict("local_login_required"));
        }
        let (operation, group, query) = match change {
            Change::Staff(value) if value != staff => (
                if value {
                    "staff.enabled"
                } else {
                    "staff.disabled"
                },
                None,
                db::query(
                    self.users
                        .sql("UPDATE nuages_user SET staff = ? WHERE id = ?"),
                )
                .bind(value)
                .bind(id),
            ),
            Change::Active(value) if value != active => (
                if value {
                    "user.activated"
                } else {
                    "user.suspended"
                },
                None,
                db::query(
                    self.users
                        .sql("UPDATE nuages_user SET active = ? WHERE id = ?"),
                )
                .bind(value)
                .bind(id),
            ),
            Change::VerifiedEmail(value) if value != email.as_deref() => {
                if self.config.email_login()
                    && let Some(address) = value
                {
                    self.cancel_email_signup(conn, address).await?;
                }
                let statement = if dialect == Dialect::Sqlite {
                    db::query(
                        self.users
                            .sql("UPDATE nuages_user SET verified_email = ? WHERE id = ?"),
                    )
                    .bind(value)
                } else {
                    db::query(self.users.sql(
                        "UPDATE nuages_user SET verified_email = ?, email_key = ? WHERE id = ?",
                    ))
                    .bind(value)
                    .bind(value.map(|s| lookup_key("email", s)))
                };
                let action = if self.config.email_login() {
                    "login.address_changed"
                } else {
                    "recovery.address_changed"
                };
                (action, None, statement.bind(id))
            }
            Change::Membership(group, member) => {
                let column = group_column(dialect);
                let exists = db::query_scalar::<i64>(format!(
                    "SELECT user_id FROM nuages_membership WHERE user_id = ? AND {column} = ?"
                ))
                .bind(id);
                let key = digest("group", group);
                let exists = if dialect == Dialect::Sqlite {
                    exists.bind(group)
                } else {
                    exists.bind(key.as_slice())
                };
                if exists.fetch_optional(&mut *conn).await?.is_some() == member {
                    return Ok(None);
                }
                let statement = if member {
                    db::query(format!(
                        "INSERT INTO nuages_membership (user_id, {column}) VALUES (?, ?)"
                    ))
                } else {
                    db::query(format!(
                        "DELETE FROM nuages_membership WHERE user_id = ? AND {column} = ?"
                    ))
                }
                .bind(id);
                let statement = if dialect == Dialect::Sqlite {
                    statement.bind(group)
                } else {
                    statement.bind(key.as_slice())
                };
                (
                    if member { "group.joined" } else { "group.left" },
                    Some(group),
                    statement,
                )
            }
            _ => return Ok(None),
        };
        if query.execute(&mut *conn).await?.rows_affected() != 1 {
            return Err(Error::Storage);
        }
        self.invalidate(conn, id).await?;
        audit(conn, Some(id), group, None, operation)
            .await
            .map(Some)
    }

    /// Changes apply to the entire group, revoking old sessions atomically.
    /// Staff status is independent of group membership and permissions.
    pub async fn set_permission(&self, group: &str, permission: &str, granted: bool) -> Result<()> {
        direct::ordinary(group)?;
        let mut tx = self.pool.begin_write().await?;
        let event = self
            .users
            .permission_on(&mut tx, group, permission, granted, None)
            .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        if let Some(event) = event {
            event.committed();
        }
        Ok(())
    }
}

// Group changes also run in the offline migration command. Use the same
// configured account table without starting a mailer or login service.
impl super::UserTable {
    async fn permission_on(
        &self,
        conn: &mut Conn,
        group: &str,
        permission: &str,
        granted: bool,
        new_member: Option<i64>,
    ) -> Result<Option<SecurityChange>> {
        if !valid_name(permission) {
            return Err(Error::Invalid("invalid permission"));
        }
        lock_group(conn, group).await?;
        let dialect = conn.dialect();
        let key = digest("group", group);
        let operation = digest("permission", permission);
        let existing = if dialect == Dialect::Sqlite {
            db::query_scalar::<String>(
                "SELECT permission FROM nuages_permission WHERE group_name = ? AND permission = ?",
            ).bind(group).bind(permission)
        } else {
            db::query_scalar::<String>(
                "SELECT permission FROM nuages_permission WHERE group_key = ? AND permission_key = ?",
            ).bind(key.as_slice()).bind(operation.as_slice())
        }.fetch_optional(&mut *conn).await?;
        if existing.as_deref().is_some_and(|value| value != permission) {
            return Err(Error::Constraint);
        }
        if existing.is_some() == granted {
            return Ok(None);
        }
        if dialect != Dialect::Sqlite {
            // Membership cannot change under our group lock. Acquire account
            // locks in key order even for overlapping groups and new members.
            db::query_scalar::<i64>(format!(
                "SELECT id FROM {} WHERE id IN
                 (SELECT user_id FROM nuages_membership WHERE group_key = ?) OR id = ?
                 ORDER BY id FOR UPDATE",
                self.name()
            ))
            .bind(key.as_slice())
            .bind(new_member.unwrap_or(0))
            .fetch_all(&mut *conn)
            .await?;
        }
        let change = match (dialect, granted) {
            (Dialect::Sqlite, true) => db::query(
                "INSERT INTO nuages_permission (group_name, permission) VALUES (?, ?)",
            ).bind(group).bind(permission),
            (Dialect::Sqlite, false) => db::query(
                "DELETE FROM nuages_permission WHERE group_name = ? AND permission = ?",
            ).bind(group).bind(permission),
            (_, true) => db::query(
                "INSERT INTO nuages_permission (group_key, permission_key, permission) VALUES (?, ?, ?)",
            ).bind(key.as_slice()).bind(operation.as_slice()).bind(permission),
            (_, false) => db::query(
                "DELETE FROM nuages_permission WHERE group_key = ? AND permission_key = ?",
            ).bind(key.as_slice()).bind(operation.as_slice()),
        };
        if change.execute(&mut *conn).await?.rows_affected() != 1 {
            return Err(Error::Storage);
        }
        let column = group_column(dialect);
        let members = format!("(SELECT user_id FROM nuages_membership WHERE {column} = ?)");
        for sql in [
            format!(
                "UPDATE {} SET auth_version = auth_version + 1 WHERE id IN {members}",
                self.name()
            ),
            format!("DELETE FROM nuages_session WHERE user_id IN {members}"),
            format!("DELETE FROM nuages_reset WHERE user_id IN {members}"),
        ] {
            let statement = db::query(sql);
            let statement = if dialect == Dialect::Sqlite {
                statement.bind(group)
            } else {
                statement.bind(key.as_slice())
            };
            statement.execute(&mut *conn).await?;
        }
        let action = if granted {
            "permission.granted"
        } else {
            "permission.revoked"
        };
        audit(conn, None, Some(group), Some(permission), action)
            .await
            .map(Some)
    }
}

/// A durable lock target also serializes grants for an empty group. All
/// membership and permission operations lock the group before its users.
async fn lock_group(conn: &mut Conn, group: &str) -> Result<()> {
    if !valid_name(group) {
        return Err(Error::Invalid("invalid group name"));
    }
    let sql = match conn.dialect() {
        Dialect::Sqlite => return Ok(()),
        Dialect::Postgres => {
            "INSERT INTO nuages_auth_group (group_key, group_name)
            VALUES (?, ?) ON CONFLICT(group_key) DO NOTHING"
        }
        Dialect::MySql => {
            "INSERT INTO nuages_auth_group (group_key, group_name)
            VALUES (?, ?) ON DUPLICATE KEY UPDATE group_key = group_key"
        }
    };
    let key = digest("group", group);
    db::query(sql)
        .bind(key.as_slice())
        .bind(group)
        .execute(&mut *conn)
        .await?;
    let name = db::query_scalar::<String>(
        "SELECT group_name FROM nuages_auth_group WHERE group_key = ? FOR UPDATE",
    )
    .bind(key.as_slice())
    .fetch_one(&mut *conn)
    .await?;
    if name != group {
        return Err(Error::Constraint);
    }
    Ok(())
}

enum Change<'a> {
    Staff(bool),
    Active(bool),
    VerifiedEmail(Option<&'a str>),
    Membership(&'a str, bool),
}
