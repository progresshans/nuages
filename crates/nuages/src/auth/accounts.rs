use super::{Actor, Auth, Error, Result, SqliteConnection, random_bytes};

impl Auth {
    pub(super) async fn actor_by_id(&self, conn: &mut SqliteConnection, id: i64) -> Result<Actor> {
        let rows = sqlx::query_as::<_, (String, bool, Option<String>)>(self.users.sql(
            "SELECT u.username, u.staff, p.permission
         FROM nuages_user u
         LEFT JOIN nuages_membership m ON m.user_id = u.id
         LEFT JOIN nuages_permission p ON p.group_name = m.group_name
         WHERE u.id = ?",
        ))
        .bind(id)
        .fetch_all(conn)
        .await?;
        let (username, staff, _) = rows.first().ok_or(Error::NotFound)?;
        self.actor(
            id,
            username.clone(),
            *staff,
            rows.into_iter().filter_map(|row| row.2).collect(),
        )
    }
}

/// Trusted local changes are recorded by target and action. There is no
/// authenticated human operator for a local command. Never persist credentials,
/// mail addresses, recovery tokens or request payloads here.
pub(super) async fn audit(
    conn: &mut SqliteConnection,
    id: Option<i64>,
    group: Option<&str>,
    permission: Option<&str>,
    action: &'static str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO nuages_account_audit (operation_id, user_id, group_name, permission, action)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(hex::encode(random_bytes::<16>()?))
    .bind(id)
    .bind(group)
    .bind(permission)
    .bind(action)
    .execute(conn)
    .await?;
    Ok(())
}

impl Auth {
    /// Bump the login generation even when there are no sessions yet. This also
    /// prevents an in-flight authentication from racing a security change.
    pub(super) async fn invalidate(&self, conn: &mut SqliteConnection, id: i64) -> Result<()> {
        let row = sqlx::query(
            self.users
                .sql("UPDATE nuages_user SET auth_version = auth_version + 1 WHERE id = ?"),
        )
        .bind(id)
        .execute(&mut *conn)
        .await?;
        if row.rows_affected() == 0 {
            return Err(Error::NotFound);
        }
        sqlx::query("DELETE FROM nuages_session WHERE user_id = ?")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        sqlx::query("DELETE FROM nuages_reset WHERE user_id = ?")
            .bind(id)
            .execute(conn)
            .await?;
        Ok(())
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && !name.chars().any(char::is_control)
}

impl Auth {
    /// Public signup accepts no staff, group, email or authorization fields.
    /// The browser still needs to log in separately after signup.
    pub async fn signup(
        &self,
        username: &str,
        password: &str,
        password_confirm: &str,
    ) -> Result<Actor> {
        if !self.config.signup_enabled() {
            return Err(Error::Forbidden);
        }
        let confirmation = self
            .config
            .confirmation_required()
            .then_some(password_confirm);
        self.create(username, password, confirmation, "signup")
            .await
    }

    /// Provision an ordinary account from a trusted local command, including
    /// in installations where public signup is disabled.
    pub async fn create_user(&self, username: &str, password: &str) -> Result<Actor> {
        self.create(username, password, None, "user.created").await
    }

    async fn create(
        &self,
        username: &str,
        password: &str,
        confirmation: Option<&str>,
        action: &'static str,
    ) -> Result<Actor> {
        let username = (self.config.identifier)(username);
        if !valid_name(&username) {
            return Err(Error::field("username", "invalid_username"));
        }
        self.config.check_password(password, confirmation)?;
        let hash = self.passwords.hash(password).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let id: i64 =
            sqlx::query_scalar(self.users.sql(
                "INSERT INTO nuages_user (username, password_hash) VALUES (?, ?) RETURNING id",
            ))
            .bind(&username)
            .bind(hash)
            .fetch_one(&mut *tx)
            .await?;
        let actor = self.actor(id, username, false, Default::default())?;
        audit(&mut tx, Some(id), None, None, action).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(actor)
    }

    /// Local lookup also finds suspended users, so operators can reactivate
    /// them. For authorization always use the authenticated session instead.
    pub async fn find_user(&self, username: &str) -> Result<Actor> {
        let mut conn = self.pool.acquire().await?;
        let id = sqlx::query_scalar(
            self.users
                .sql("SELECT id FROM nuages_user WHERE username = ?"),
        )
        .bind((self.config.identifier)(username))
        .fetch_one(&mut *conn)
        .await?;
        self.actor_by_id(&mut conn, id).await
    }

    pub async fn revoke_all(&self, id: i64) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        self.invalidate(&mut tx, id).await?;
        audit(&mut tx, Some(id), None, None, "sessions.revoked").await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)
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
        let Some((local, domain)) = email.split_once('@') else {
            return Err(Error::field("email", "invalid_email"));
        };
        if !valid_name(email)
            || local.is_empty()
            || domain.is_empty()
            || domain.contains('@')
            || email.chars().any(char::is_whitespace)
        {
            return Err(Error::field("email", "invalid_email"));
        }
        self.account_change(id, Change::VerifiedEmail(Some(email)))
            .await
    }

    pub async fn clear_verified_email(&self, id: i64) -> Result<()> {
        self.account_change(id, Change::VerifiedEmail(None)).await
    }

    pub async fn set_membership(&self, id: i64, group: &str, member: bool) -> Result<()> {
        if !valid_name(group) {
            return Err(Error::Invalid("invalid group name"));
        }
        self.account_change(id, Change::Membership(group, member))
            .await
    }

    /// A local administrative command grants staff status, membership and
    /// a group permission as one operation. Every changed grant is audited.
    pub async fn provision_staff(&self, id: i64, group: &str, permission: &str) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        self.change_on(&mut tx, id, Change::Staff(true)).await?;
        self.permission_on(&mut tx, group, permission, true).await?;
        self.change_on(&mut tx, id, Change::Membership(group, true))
            .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }

    async fn account_change(&self, id: i64, change: Change<'_>) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        self.change_on(&mut tx, id, change).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }

    async fn change_on(
        &self,
        conn: &mut SqliteConnection,
        id: i64,
        change: Change<'_>,
    ) -> Result<()> {
        let (staff, active, email) = sqlx::query_as::<_, (bool, bool, Option<String>)>(
            self.users
                .sql("SELECT staff, active, verified_email FROM nuages_user WHERE id = ?"),
        )
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
        let (operation, group, query) = match change {
            Change::Staff(value) if value != staff => (
                if value { "staff.enabled" } else { "staff.disabled" },
                None,
                sqlx::query(self.users.sql("UPDATE nuages_user SET staff = ? WHERE id = ?")).bind(value).bind(id),
            ),
            Change::Active(value) if value != active => (
                if value { "user.activated" } else { "user.suspended" },
                None,
                sqlx::query(self.users.sql("UPDATE nuages_user SET active = ? WHERE id = ?")).bind(value).bind(id),
            ),
            Change::VerifiedEmail(value) if value != email.as_deref() => (
                "recovery.address_changed",
                None,
                sqlx::query(self.users.sql("UPDATE nuages_user SET verified_email = ? WHERE id = ?")).bind(value).bind(id),
            ),
            Change::Membership(group, member) => (
                if member { "group.joined" } else { "group.left" },
                Some(group),
                sqlx::query(if member {
                    "INSERT INTO nuages_membership (user_id, group_name) VALUES (?, ?) ON CONFLICT DO NOTHING"
                } else {
                    "DELETE FROM nuages_membership WHERE user_id = ? AND group_name = ?"
                }).bind(id).bind(group),
            ),
            _ => return Ok(()),
        };
        if query.execute(&mut *conn).await?.rows_affected() != 0 {
            self.invalidate(conn, id).await?;
            audit(conn, Some(id), group, None, operation).await?;
        }
        Ok(())
    }

    /// Changes apply to the entire group, revoking old sessions atomically.
    /// Staff status is independent of group membership and permissions.
    pub async fn set_permission(&self, group: &str, permission: &str, granted: bool) -> Result<()> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        self.permission_on(&mut tx, group, permission, granted)
            .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }

    async fn permission_on(
        &self,
        conn: &mut SqliteConnection,
        group: &str,
        permission: &str,
        granted: bool,
    ) -> Result<()> {
        if !valid_name(group) || !valid_name(permission) {
            return Err(Error::Invalid("invalid group or permission"));
        }
        let changed = sqlx::query(if granted {
            "INSERT INTO nuages_permission (group_name, permission) VALUES (?, ?) ON CONFLICT DO NOTHING"
        } else {
            "DELETE FROM nuages_permission WHERE group_name = ? AND permission = ?"
        })
        .bind(group)
        .bind(permission)
        .execute(&mut *conn)
        .await?;
        if changed.rows_affected() != 0 {
            for sql in [
                "UPDATE nuages_user SET auth_version = auth_version + 1
                 WHERE id IN (SELECT user_id FROM nuages_membership WHERE group_name = ?)",
                "DELETE FROM nuages_session WHERE user_id IN
                 (SELECT user_id FROM nuages_membership WHERE group_name = ?)",
                "DELETE FROM nuages_reset WHERE user_id IN
                 (SELECT user_id FROM nuages_membership WHERE group_name = ?)",
            ] {
                sqlx::query(self.users.sql(sql))
                    .bind(group)
                    .execute(&mut *conn)
                    .await?;
            }
            let action = if granted {
                "permission.granted"
            } else {
                "permission.revoked"
            };
            audit(conn, None, Some(group), Some(permission), action).await?;
        }
        Ok(())
    }
}

enum Change<'a> {
    Staff(bool),
    Active(bool),
    VerifiedEmail(Option<&'a str>),
    Membership(&'a str, bool),
}
