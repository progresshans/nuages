//! A public UUID identifies exactly one stable, private login principal.
//! Private identifiers stay on sessions, recovery records, grants and the
//! original audit trail. Application foreign keys reference the UUID itself.
use super::{Accounts, Actor, Auth, Error, Result, UserModel, UserTable};
use crate::{
    AuditEntry, ObjectId, UuidKey,
    data::{Entity, Key, Kind},
    db::{self, Conn, Pool, TxMode},
};
use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet},
};

mod schema;
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(crate) use schema::identity_ddl;

/// A typed public account key for trusted local reports. Pass the account's
/// `Key<M>` or `UuidKey<M>` directly to [crate::Application::snapshot_for].
/// A bare identifier cannot establish which account marker it belongs to.
#[derive(Clone, Copy)]
pub struct AccountKey {
    model: TypeId,
    id: ObjectId,
}

impl AccountKey {
    pub(crate) fn public_id(self) -> ObjectId {
        self.id
    }
}

impl<M: Entity> From<Key<M>> for AccountKey {
    fn from(key: Key<M>) -> Self {
        Self {
            model: TypeId::of::<M>(),
            id: key.into(),
        }
    }
}

impl<M: Entity> From<UuidKey<M>> for AccountKey {
    fn from(key: UuidKey<M>) -> Self {
        Self {
            model: TypeId::of::<M>(),
            id: key.into(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Identity {
    pub public: UserModel,
    pub active: bool,
}

impl Accounts {
    /// Add immutable UUIDs while the app still uses its original integer
    /// references. Apply this release before upgrading existing account FKs.
    #[must_use]
    pub fn prepare_uuid_identity<M: Entity>(mut self) -> Self {
        self.identity = Some(Identity {
            public: UserModel::of::<M>(),
            active: false,
        });
        self
    }

    /// Use a dedicated UUID primary key for account references, responses
    /// and audit lookups. The login table selected by user_model stays private.
    /// Activation invalidates previously issued credentials at migrations apply.
    #[must_use]
    pub fn uuid_identity<M: Entity>(mut self) -> Self {
        self.identity = Some(Identity {
            public: UserModel::of::<M>(),
            active: true,
        });
        self
    }

    pub(crate) fn uses_uuid(&self) -> bool {
        self.identity.is_some_and(|identity| identity.active)
    }

    pub(crate) fn principal_table(&self) -> &'static str {
        self.model.table
    }

    pub(crate) fn identity_plan(&self) -> Option<&'static str> {
        self.identity.map(|i|if i.active {
            "Verify UUID account references. First activation invalidates sessions, tokens and account proofs."
        } else {
            "Prepare UUID account identities. Existing integer accounts remain active."
        })
    }

    pub(crate) async fn identity_status(&self, pool: &Pool) -> Result<&'static str> {
        let identity = self.identity.ok_or(Error::Internal)?;
        let schema = match pool.dialect() {
            db::Dialect::Sqlite => {
                "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='nuages_identity_state'"
            }
            db::Dialect::Postgres => {
                "SELECT 1 FROM information_schema.tables WHERE table_schema=current_schema() AND table_name='nuages_identity_state'"
            }
            db::Dialect::MySql => {
                "SELECT 1 FROM information_schema.tables WHERE table_schema=DATABASE() AND table_name='nuages_identity_state'"
            }
        };
        let stage = if db::query(schema).fetch_optional(pool).await?.is_none() {
            0
        } else {
            db::query_scalar::<i64>("SELECT stage_no FROM nuages_identity_state WHERE singleton=1")
                .fetch_optional(pool)
                .await?
                .unwrap_or(0)
        };
        match (stage, identity.active) {
            (0, _) => Ok("UUID identity preparation pending"),
            (1, true) => Ok("UUID identity activation pending"),
            (1, false) => Ok("UUID identities prepared"),
            (2, true) => Ok("UUID identities active"),
            _ => Err(Error::Schema(
                "UUID identity mode does not match this release".into(),
            )),
        }
    }

    // This is a separate, restartable data transaction. The schema journal
    // can already be durable if the process stops before this step. Startup
    // requires the matching data checkpoint and never fills missing rows.
    pub(crate) async fn reconcile_identity(
        &self,
        pool: &Pool,
        apply: bool,
        audit: bool,
    ) -> Result<()> {
        let Some(identity) = self.identity else {
            return Ok(());
        };
        let principal = UserTable::new(self)?;
        let mut tx = if apply {
            pool.begin_write().await?
        } else {
            pool.begin_with(TxMode::Snapshot, None).await?
        };
        if apply {
            let reserve = match pool.dialect() {
                db::Dialect::MySql => {
                    "INSERT INTO nuages_identity_state (singleton, stage_no) VALUES (1, 0) ON DUPLICATE KEY UPDATE singleton = singleton"
                }
                _ => {
                    "INSERT INTO nuages_identity_state (singleton, stage_no) VALUES (1, 0) ON CONFLICT(singleton) DO NOTHING"
                }
            };
            db::query(reserve).execute(&mut *tx).await?;
        }
        let lock = if apply {
            pool.dialect().for_update()
        } else {
            ""
        };
        let stage = db::query_scalar::<i64>(format!(
            "SELECT stage_no FROM nuages_identity_state WHERE singleton=1{lock}"
        ))
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or(0);
        let expected = identity.stage();
        if stage > expected || (!apply && stage != expected) {
            return Err(Error::Schema("UUID account identity activation does not match this app. Check the release and migrations apply".into()));
        }
        if stage == 0 {
            identity.populate(&mut tx, principal.name()).await?;
        }
        identity.verify(&mut tx, principal.name(), audit).await?;
        if stage < expected {
            if identity.active {
                db::query(format!(
                    "UPDATE {} SET auth_version=auth_version+1",
                    principal.name()
                ))
                .execute(&mut *tx)
                .await?;
                for sql in ["DELETE FROM nuages_session", "DELETE FROM nuages_reset"] {
                    db::query(sql).execute(&mut *tx).await?;
                }
                if self.email_login() {
                    db::query("DELETE FROM nuages_email_proof")
                        .execute(&mut *tx)
                        .await?;
                }
                #[cfg(feature = "github")]
                if self.github_enabled() {
                    db::query("DELETE FROM nuages_github_flow")
                        .execute(&mut *tx)
                        .await?;
                }
                #[cfg(any(feature = "google", feature = "microsoft"))]
                if self.oidc_enabled() {
                    db::query("DELETE FROM nuages_oidc_flow")
                        .execute(&mut *tx)
                        .await?;
                }
                #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
                if self.social_providers().next().is_some() {
                    for sql in [
                        "DELETE FROM nuages_social_intent",
                        "DELETE FROM nuages_social_fresh",
                        "DELETE FROM nuages_social_recovery",
                    ] {
                        db::query(sql).execute(&mut *tx).await?;
                    }
                }
                if self.api_tokens_enabled() {
                    db::query("DELETE FROM nuages_api_token")
                        .execute(&mut *tx)
                        .await?;
                }
            }
            if db::query(
                "UPDATE nuages_identity_state SET stage_no=? WHERE singleton=1 AND stage_no=?",
            )
            .bind(expected)
            .bind(stage)
            .execute(&mut *tx)
            .await?
            .rows_affected()
                != 1
            {
                return Err(Error::Storage);
            }
        }
        if apply {
            tx.commit().await.map_err(|_| Error::CommitUnknown)
        } else {
            Ok(tx.rollback().await?)
        }
    }
}

impl Identity {
    fn stage(self) -> i64 {
        if self.active { 2 } else { 1 }
    }

    pub(super) async fn insert<'a>(
        self,
        conn: &mut Conn,
        users: impl ExactSizeIterator<Item = (i64, &'a str)>,
    ) -> Result<()> {
        let count = users.len();
        let mut insert = db::query(format!(
            "INSERT INTO \"{}\" (id,principal_id,username) VALUES ",
            self.public.table
        ));
        for (position, (id, username)) in users.enumerate() {
            if position != 0 {
                insert.push(",");
            }
            insert
                .push("(")
                .push_bind(UuidKey::<()>::new_v4()?.to_string())
                .push(",")
                .push_bind(id)
                .push(",")
                .push_bind(username)
                .push(")");
        }
        if insert.execute(conn).await?.rows_affected() != count as u64 {
            return Err(Error::Storage);
        }
        Ok(())
    }

    async fn populate(self, conn: &mut Conn, principal: &str) -> Result<()> {
        let table = self.public.table;
        // A partially populated table without a checkpoint is not an empty
        // installation. Reissuing identifiers would silently change owners.
        if db::query(format!("SELECT 1 FROM \"{table}\" LIMIT 1"))
            .fetch_optional(&mut *conn)
            .await?
            .is_some()
        {
            return Err(Error::Schema(
                "UUID identities exist without their activation checkpoint".into(),
            ));
        }
        // Three parameters per row. Keep one group within the ORM's
        // conservative budget of 900 bound values on every engine.
        let mut last = 0_i64;
        loop {
            let rows = db::query_as::<(i64, String)>(format!(
                "SELECT id,username FROM {principal} WHERE id>? ORDER BY id LIMIT 300{}",
                conn.dialect().for_update()
            ))
            .bind(last)
            .fetch_all(&mut *conn)
            .await?;
            let Some((end, _)) = rows.last() else { break };
            self.insert(conn, rows.iter().map(|(id, name)| (*id, name.as_str())))
                .await?;
            last = *end;
        }
        Ok(())
    }

    async fn verify(self, conn: &mut Conn, principal: &str, audit: bool) -> Result<()> {
        let table = self.public.table;
        let mut probes = vec![
            format!(
                "SELECT 1 FROM {principal} p LEFT JOIN \"{table}\" i ON i.principal_id=p.id WHERE p.id<=0 OR i.id IS NULL OR i.username<>p.username LIMIT 1"
            ),
            format!(
                "SELECT 1 FROM nuages_account_audit a LEFT JOIN \"{table}\" i ON i.principal_id=a.user_id WHERE a.user_id IS NOT NULL AND i.id IS NULL LIMIT 1"
            ),
        ];
        if audit {
            probes.push(format!("SELECT 1 FROM nuages_audit a LEFT JOIN \"{table}\" i ON i.principal_id=a.actor_id WHERE i.id IS NULL LIMIT 1"));
        }
        for sql in probes {
            if db::query(sql).fetch_optional(&mut *conn).await?.is_some() {
                return Err(Error::Schema("unreconciled UUID account or historical audit actor. Restore the original identity mapping".into()));
            }
        }
        Ok(())
    }
}

impl Actor {
    // Capture identity only. A future command always reloads live grants.
    pub(crate) fn account_key(&self) -> AccountKey {
        AccountKey {
            model: self.model,
            id: self.public_id,
        }
    }

    /// Authenticated application identity. Serialized as a decimal string
    /// for integer accounts and a canonical UUID for UUID accounts.
    pub fn public_id(&self) -> ObjectId {
        self.public_id
    }

    /// A marker with the same SQL name but a different Rust type is rejected.
    pub fn uuid_key_for<M: Entity>(&self) -> Option<UuidKey<M>> {
        match self.public_id {
            ObjectId::Uuid(id) if self.model == TypeId::of::<M>() => Some(id.typed()),
            _ => None,
        }
    }
}

impl Auth {
    pub(super) async fn account_id(
        &self,
        conn: &mut Conn,
        id: i64,
        username: &str,
    ) -> Result<ObjectId> {
        if let Some(identity) = self.config.identity {
            let (key,name)=db::query_as::<(String,String)>(format!(
                "SELECT i.id,i.username FROM \"{}\" i JOIN nuages_identity_state s ON s.singleton=1 AND s.stage_no=? WHERE i.principal_id=?", identity.public.table
            )).bind(identity.stage()).bind(id).fetch_optional(conn).await?.ok_or(Error::Storage)?;
            if name != username {
                return Err(Error::Storage);
            }
            if identity.active {
                return key.parse().map(ObjectId::Uuid).map_err(|_| Error::Storage);
            }
        }
        Ok(ObjectId::Integer(Key::new(id)?))
    }

    /// Resolve the public key, account and grants on the command connection.
    /// Recheck the mapping after locking a writer's login principal.
    pub(crate) async fn operator_on(
        &self,
        conn: &mut Conn,
        key: AccountKey,
        write: bool,
    ) -> Result<Actor> {
        if self.config.account_type() != key.model {
            return Err(Error::Forbidden);
        }
        let id = match key.id {
            ObjectId::Integer(id) if !self.config.uses_uuid() => id.get(),
            ObjectId::Uuid(id) if self.config.uses_uuid() => db::query_scalar::<i64>(format!(
                "SELECT principal_id FROM \"{}\" WHERE id=?",
                self.config.user_table()
            ))
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(Error::LoginRequired)?,
            _ => return Err(Error::Forbidden),
        };
        let actor = self.command_actor(conn, id, write).await?;
        if actor.public_id() != key.id {
            return Err(Error::Forbidden);
        }
        Ok(actor)
    }

    /// Resolve all actors on the caller's connection. Never substitute a
    /// private integer if a UUID mapping is missing or malformed.
    pub(crate) async fn public_audit_actors(
        &self,
        conn: &mut Conn,
        entries: &mut [AuditEntry],
    ) -> Result<()> {
        if !self.config.uses_uuid() {
            return Ok(());
        }
        let ids = entries
            .iter()
            .map(|entry| entry.actor_id.parse::<i64>().map_err(|_| Error::Storage))
            .collect::<Result<BTreeSet<_>>>()?;
        let mut keys = BTreeMap::new();
        let ids: Vec<_> = ids.into_iter().collect();
        for batch in ids.chunks(512) {
            let mut query = db::query(format!(
                "SELECT principal_id,id FROM \"{}\" WHERE principal_id IN (",
                self.config.user_table()
            ));
            for (index, id) in batch.iter().enumerate() {
                if index > 0 {
                    query.push(",");
                }
                query.push_bind(*id);
            }
            query.push(")");
            for (id, key) in query
                .scalar::<(i64, String)>()
                .fetch_all(&mut *conn)
                .await?
            {
                key.parse::<UuidKey<()>>().map_err(|_| Error::Storage)?;
                keys.insert(id.to_string(), key);
            }
        }
        for entry in entries {
            entry.actor_id = keys.get(&entry.actor_id).ok_or(Error::Storage)?.clone();
        }
        Ok(())
    }
}
