//! Cache only the result of an authorized read. The database transaction is
//! authoritative for both permissions and the version of a resource group.
use crate::{App, Command, Error, Result, auth::Actor, db};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

mod invalidation;
pub(crate) use invalidation::{Dependencies, Invalidation, flush};

#[cfg(feature = "redis")]
mod remote;
pub(crate) const SCHEMA: &str = include_str!("cache/schema.sql");

type DigestKey = [u8; 32];
type Bytes = Arc<[u8]>;

/// A bounded process-local LRU or a Redis-compatible store. Use an explicit
/// namespace unique to this application and its database deployment.
#[derive(Clone)]
pub struct Cache {
    namespace: String,
    backend: Arc<Backend>,
}
enum Backend {
    Memory(Mutex<hashlink::LruCache<DigestKey, (Instant, Bytes)>>),
    #[cfg(feature = "redis")]
    Redis(remote::Remote),
}

impl Cache {
    /// Reusing an Arc-backed cache from another database could return data
    /// from a different fixture with identical account and model IDs.
    #[cfg(feature = "sqlite")]
    pub(crate) fn for_test(&self) -> Result<Self> {
        match self.backend.as_ref() {
            Backend::Memory(cache) => {
                let entries = cache.lock().map_err(|_| Error::Internal)?.capacity();
                Self::memory(&self.namespace, entries)
            }
            #[cfg(feature = "redis")]
            Backend::Redis(_) => Err(Error::Schema(
                "App::test requires an in-memory cache".into(),
            )),
        }
    }

    pub fn memory(namespace: &str, entries: usize) -> Result<Self> {
        if entries == 0 {
            return Err(Error::Invalid("zero cache capacity"));
        }
        Self::new(
            namespace,
            Backend::Memory(Mutex::new(hashlink::LruCache::new(entries))),
        )
    }

    /// Lazy connection. An unreachable cache is a miss, never an authorization grant.
    #[cfg(feature = "redis")]
    pub fn redis(namespace: &str, url: &str, timeout: Duration) -> Result<Self> {
        Self::new(
            namespace,
            Backend::Redis(remote::Remote::new(url, timeout)?),
        )
    }

    fn new(namespace: &str, backend: Backend) -> Result<Self> {
        if namespace.trim().is_empty() {
            return Err(Error::Invalid("empty cache namespace"));
        }
        Ok(Self {
            namespace: namespace.to_owned(),
            backend: Arc::new(backend),
        })
    }
    async fn get(&self, key: &DigestKey) -> Option<Bytes> {
        match self.backend.as_ref() {
            Backend::Memory(cache) => {
                let mut cache = cache.lock().ok()?;
                let (end, value) = cache.get(key)?;
                if *end > Instant::now() {
                    Some(value.clone())
                } else {
                    cache.remove(key);
                    None
                }
            }
            #[cfg(feature = "redis")]
            Backend::Redis(remote) => remote.get(key).await,
        }
    }
    async fn store(&self, key: DigestKey, value: Bytes, ttl: Duration) {
        match self.backend.as_ref() {
            Backend::Memory(cache) => {
                if let Some(end) = Instant::now().checked_add(ttl)
                    && let Ok(mut cache) = cache.lock()
                {
                    cache.insert(key, (end, value));
                }
            }
            #[cfg(feature = "redis")]
            Backend::Redis(remote) => remote.store(&key, value, ttl).await,
        }
    }
}

impl App {
    /// Enable shared report caching. The application still registers commands
    /// and chooses which reads are safe to reuse.
    pub fn cache(mut self, cache: Cache) -> Self {
        self.cache = Some(cache);
        self
    }
}

/// Resource name groups invalidations. Bump the representation version
/// when changing semantics. Additional inputs must be declared via `vary`.
pub struct CacheKey {
    resource: &'static str,
    version: u32,
    inputs: Vec<DigestKey>,
    ttl: Option<Duration>,
}
impl CacheKey {
    /// Reuse only within a single read snapshot until `shared` is selected.
    pub fn new(resource: &'static str, version: u32) -> Self {
        Self {
            resource,
            version,
            inputs: Vec::new(),
            ttl: None,
        }
    }
    /// Add a business dimension such as an account preference or filter.
    pub fn vary(mut self, value: impl Serialize) -> Result<Self> {
        self.inputs.push(hash(&value)?);
        Ok(self)
    }
    /// Also reuse across requests in the configured cache. Expiry is
    /// independent of explicit transactional invalidation.
    pub fn shared(mut self, ttl: Duration) -> Result<Self> {
        if ttl.as_millis() == 0 || ttl.as_millis() > i64::MAX as u128 {
            return Err(Error::Invalid(
                "expected a positive millisecond cache lifetime",
            ));
        }
        self.ttl = Some(ttl);
        Ok(self)
    }
}

fn hash(value: &impl Serialize) -> Result<DigestKey> {
    Ok(Sha256::digest(serde_json::to_vec(value)?).into())
}

#[derive(Default)]
pub(crate) struct Reads {
    pub(crate) request: Option<DigestKey>,
    pub(crate) member: Option<DigestKey>,
    values: HashMap<DigestKey, Bytes>,
}

impl Reads {
    pub(crate) fn select(&mut self, ctx: &crate::Context) -> Result<()> {
        self.request = Some(hash(&(&ctx.path, &ctx.query, ctx.language(), ctx.form))?);
        Ok(())
    }
    pub(crate) fn membership<M: crate::data::Model>(&mut self, m: &M) -> Result<()> {
        self.member = Some(hash(&(
            M::TABLE,
            M::FIELDS.iter().map(|f| m.value(f)).collect::<Vec<_>>(),
        ))?);
        Ok(())
    }
}

impl Command {
    /// Authorize on every call, even when a value is available. Establish any
    /// organization membership *before* reading. Only snapshots may cache.
    /// The loader must be a side-effect-free projection of this snapshot.
    pub async fn cached<T: Serialize + DeserializeOwned>(
        &mut self,
        key: &CacheKey,
        allow: impl FnOnce(&Actor) -> bool,
        load: impl AsyncFnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.check_ready()?;
        if self.reads.request.is_none() || !self.is_read_only() || !allow(self.actor()) {
            return Err(Error::Forbidden);
        }
        let deadline = self.connection_mut().deadline()?.cloned();
        let result = match deadline {
            Some(deadline) => {
                let result = deadline.wait(self.load_cached(key, load)).await;
                result.map_err(|reason| Error::from(self.connection_mut().interrupt(reason)))?
            }
            None => self.load_cached(key, load).await,
        };
        self.check_ready()?;
        result
    }

    async fn load_cached<T: Serialize + DeserializeOwned>(
        &mut self,
        key: &CacheKey,
        load: impl AsyncFnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let member = self.reads.member;
        let organization = self.organization();
        if organization.is_some() && member.is_none() {
            return Err(Error::Forbidden);
        }
        if key.resource.trim().is_empty() {
            return Err(Error::Invalid("cache resource"));
        }
        let local = hash(&(
            self.reads.request,
            organization,
            member,
            key.resource,
            key.version,
            &key.inputs,
            key.ttl,
            std::any::type_name::<T>(),
        ))?;
        if let Some(value) = self
            .reads
            .values
            .get(&local)
            .and_then(|v| serde_json::from_slice(v).ok())
        {
            return Ok(value);
        }
        let shared = if let (Some(ttl), Some(cache)) =
            (key.ttl, self.runtime_for_cache().cache.clone())
        {
            let auth = self
                .runtime_for_cache()
                .auth
                .as_ref()
                .ok_or(Error::LoginRequired)?;
            let account = auth.config().principal_table();
            let id = self.actor().id;
            // A stale reader may publish after a writer commits. Its old
            // generation is unreachable by snapshots opened after the commit.
            let scoped = self.storage.cache.scoped_key(key.resource, organization)?;
            let generation_sql =
                "COALESCE((SELECT generation FROM nuages_cache_generation WHERE cache_key = ?), 0)";
            let extra = scoped
                .map(|_| format!(", {generation_sql}"))
                .unwrap_or_default();
            let mut query = db::query(format!(
                "SELECT auth_version, {generation_sql}{extra} FROM {} WHERE id = ? AND active = 1",
                auth.principal_sql_name()
            ))
            .bind(hash(&key.resource)?.as_slice());
            if let Some(key) = scoped {
                query = query.bind(key.as_slice());
            }
            let row = query
                .bind(id)
                .fetch_optional(self.connection_mut())
                .await?
                .ok_or(Error::LoginRequired)?;
            let auth_version: i64 = row.try_get(0)?;
            let generation: i64 = row.try_get(1)?;
            let digest = hash(&(
                &cache.namespace,
                &self.runtime_for_cache().origin,
                account,
                id,
                self.actor().public_id(),
                auth_version,
                generation,
                local,
            ))?;
            // A manual invalidation still covers every organization.
            let digest = if scoped.is_some() {
                hash(&(digest, row.try_get::<i64>(2)?))?
            } else {
                digest
            };
            if let Some(bytes) = cache.get(&digest).await
                && let Ok(hit) = serde_json::from_slice(&bytes)
            {
                self.check_ready()?;
                self.reads.values.insert(local, bytes);
                return Ok(hit);
            }
            Some((cache, digest, ttl))
        } else {
            None
        };
        self.check_ready()?;
        let value = load(self).await?;
        self.check_ready()?;
        if organization != self.organization() || member != self.reads.member {
            return Err(Error::Forbidden);
        }
        if let Ok(data) = serde_json::to_vec(&value) {
            let bytes: Bytes = data.into();
            if let Some((cache, digest, ttl)) = shared {
                cache.store(digest, bytes.clone(), ttl).await;
                self.check_ready()?;
            }
            self.reads.values.insert(local, bytes);
        }
        Ok(value)
    }

    /// Invalidate the group atomically with a business change. No remote
    /// cache call is made in a write transaction. Savepoint rollback also
    /// rolls this back, and a cache outage cannot hide the new generation.
    pub async fn invalidate_cache(&mut self, resource: &str) -> Result<()> {
        self.require_write()?;
        if resource.trim().is_empty() {
            return Err(Error::Invalid("cache resource"));
        }
        if self.runtime_for_cache().cache.is_none() {
            return Ok(());
        }
        let key = hash(&resource)?;
        self.rollback_only = true;
        invalidation::advance(self.connection_mut(), key).await?;
        self.rollback_only = false;
        Ok(())
    }
}
