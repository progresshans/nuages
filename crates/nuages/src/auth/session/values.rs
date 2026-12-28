//! Opt-in application preferences for the current authenticated browser.
//! Never give the app the database selector, a token or a writable session.
use super::{Dialect, Error, Result, db, digest};
use crate::{App, Check, Context};
use serde::{Serialize, de::DeserializeOwned};
use std::{any::TypeId, marker::PhantomData};

/// A non-secret preference stored as JSON in the browser session's database.
/// Use a distinct, versioned key per format and register it once per app.
/// Never store credentials or treat preferences as authorization decisions.
///
/// ```no_run
/// use nuages::prelude::*;
/// const PUBLIC_ONLY: SessionKey<bool> = SessionKey::new("library.public-only.v1");
/// let app = App::new("Books").accounts(Accounts::username()).session_key(PUBLIC_ONLY);
/// # async fn show(ctx: Context) -> Result<()> {
/// let public_only = ctx.session_get(PUBLIC_ONLY).await?.unwrap_or(false);
/// # Ok(())
/// # }
/// ```
pub struct SessionKey<T> {
    name: &'static str,
    value: PhantomData<fn(T) -> T>,
}

impl<T> Copy for SessionKey<T> {}

impl<T> Clone for SessionKey<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> SessionKey<T> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            value: PhantomData,
        }
    }
}

impl App {
    /// Enable a single typed preference for authenticated browser sessions.
    /// The first key adds a separate schema module. Keep that module installed
    /// and migrate the project before starting processes which use it.
    #[track_caller]
    #[must_use]
    pub fn session_key<T: Serialize + DeserializeOwned + 'static>(
        mut self,
        key: SessionKey<T>,
    ) -> Self {
        let name = key.name;
        let keys = &mut self.registry.access.session_keys;
        if name.is_empty()
            || name.trim() != name
            || name.chars().any(char::is_control)
            || keys.contains_key(name)
        {
            self.reject(
                Error::Schema("invalid or duplicate application session key".into()),
                Check::error(
                    "nuages.session.key",
                    "Invalid or duplicate application session key.",
                    "Register each nonempty key once without control characters or surrounding whitespace.",
                ),
            );
        } else {
            keys.insert(name, TypeId::of::<T>());
            self.registry.requires_accounts = true;
        }
        self
    }
}

impl Context {
    fn preference_slot<T: 'static>(&self, key: SessionKey<T>) -> Result<[u8; 32]> {
        self.require_user()?;
        self.session()?;
        if self.state.storage.session_keys.get(key.name) != Some(&TypeId::of::<T>()) {
            return Err(Error::Schema("unregistered or mistyped session key".into()));
        }
        Ok(digest("session-value", key.name))
    }

    /// Read the current browser's value. None means absent, even if T is
    /// itself optional. An incompatible JSON format returns [Error::SessionValue].
    /// Call before opening another transaction or after it finishes.
    pub async fn session_get<T: DeserializeOwned + 'static>(
        &self,
        key: SessionKey<T>,
    ) -> Result<Option<T>> {
        let slot = self.preference_slot(key)?;
        let auth = self.auth()?;
        let session = self.session()?;
        let mut tx = auth.pool.begin_with(db::TxMode::Snapshot, None).await?;
        // Resolve the session, expiry and active user on the same snapshot.
        auth.reader_on(&mut tx, session).await?;
        let text = db::query_scalar::<String>(
            "SELECT value_json FROM nuages_session_value WHERE selector = ? AND slot = ?",
        )
        .bind(auth.selector(session.token()).as_slice())
        .bind(slot.as_slice())
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        decode(text)
    }

    /// Replace one preference in an independent transaction. Safe methods
    /// cannot write. Concurrent saves to one key use the last committed value.
    /// Do not call while holding a database transaction.
    pub async fn session_set<T: Serialize + 'static>(
        &self,
        key: SessionKey<T>,
        value: &T,
    ) -> Result<()> {
        let slot = self.preference_slot(key)?;
        if self.read_only {
            return Err(Error::Forbidden);
        }
        let text = serde_json::to_string(value).map_err(|_| Error::SessionValue)?;
        self.change_preference(slot, false, |_| Ok((Some(text), ())))
            .await
    }

    /// Remove a preference even if its old JSON cannot be deserialized.
    /// Like [Self::session_set], this commits independently of business data.
    pub async fn session_remove<T: 'static>(&self, key: SessionKey<T>) -> Result<()> {
        let slot = self.preference_slot(key)?;
        self.change_preference(slot, false, |_| Ok((None, ())))
            .await
    }

    /// Read, change and save a typed browser preference under one session
    /// lock. The synchronous callback runs once after rechecking the session.
    /// Returning an error leaves the old value intact. Use only for short
    /// calculations; never perform external work under this lock.
    pub async fn session_update<T: Serialize + DeserializeOwned + 'static>(
        &self,
        key: SessionKey<T>,
        change: impl FnOnce(Option<T>) -> Result<T>,
    ) -> Result<T> {
        let slot = self.preference_slot(key)?;
        self.change_preference(slot, true, |text| {
            let updated = change(decode(text)?)?;
            let value = serde_json::to_string(&updated).map_err(|_| Error::SessionValue)?;
            Ok((Some(value), updated))
        })
        .await
    }

    /// Remove and return the previous value as a single session change.
    /// A competing take sees absence, unless another write intervenes.
    /// Incompatible JSON is retained so the caller can recover explicitly.
    /// Not a delivery guarantee: a response can be lost after commit.
    pub async fn session_take<T: DeserializeOwned + 'static>(
        &self,
        key: SessionKey<T>,
    ) -> Result<Option<T>> {
        let slot = self.preference_slot(key)?;
        self.change_preference(slot, true, |text| Ok((None, decode(text)?)))
            .await
    }

    async fn change_preference<R>(
        &self,
        slot: [u8; 32],
        read: bool,
        change: impl FnOnce(Option<String>) -> Result<(Option<String>, R)>,
    ) -> Result<R> {
        if self.read_only {
            return Err(Error::Forbidden);
        }
        let auth = self.auth()?;
        let session = self.session()?;
        let mut tx = auth.pool.begin_write().await?;
        // Recheck after waiting for any concurrent logout or grant change.
        // actor_on locks the user, then session, before any preference rows.
        auth.actor_on(&mut tx, session).await?;
        let selector = auth.selector(session.token());
        let previous = if read {
            db::query_scalar::<String>(format!(
                "SELECT value_json FROM nuages_session_value WHERE selector = ? AND slot = ?{}",
                tx.dialect().for_update()
            ))
            .bind(selector.as_slice())
            .bind(slot.as_slice())
            .fetch_optional(&mut *tx)
            .await?
        } else {
            None
        };
        let (text, result) = change(previous)?;
        if let Some(value) = text {
            let mysql = tx.dialect() == Dialect::MySql;
            let sql = if mysql {
                "INSERT INTO nuages_session_value (selector,slot,value_json) VALUES (?,?,?)
                 ON DUPLICATE KEY UPDATE value_json = ?"
            } else {
                "INSERT INTO nuages_session_value (selector,slot,value_json) VALUES (?,?,?)
                 ON CONFLICT(selector,slot) DO UPDATE SET value_json = excluded.value_json"
            };
            let mut save = db::query(sql)
                .bind(selector.as_slice())
                .bind(slot.as_slice())
                .bind(value.as_str());
            if mysql {
                save = save.bind(value.as_str());
            }
            save.execute(&mut *tx).await?;
        } else {
            db::query("DELETE FROM nuages_session_value WHERE selector = ? AND slot = ?")
                .bind(selector.as_slice())
                .bind(slot.as_slice())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(result)
    }
}

fn decode<T: DeserializeOwned>(text: Option<String>) -> Result<Option<T>> {
    text.map(|value| serde_json::from_str(&value).map_err(|_| Error::SessionValue))
        .transpose()
}
