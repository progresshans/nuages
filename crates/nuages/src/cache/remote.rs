//! Redis and Valkey are optional accelerators. Errors are misses, and keys
//! contain neither request arguments nor account identifiers in clear text.
use super::{Bytes, DigestKey};
use crate::{Error, Result};
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use std::time::Duration;
use tokio::{sync::OnceCell, time::timeout};

pub(super) struct Remote {
    client: redis::Client,
    manager: OnceCell<ConnectionManager>,
    budget: Duration,
}

impl Remote {
    pub(super) fn new(url: &str, budget: Duration) -> Result<Self> {
        let invalid = || Error::Schema("invalid Redis cache settings".into());
        let parsed = url::Url::parse(url).map_err(|_| invalid())?;
        if !matches!(parsed.scheme(), "redis" | "rediss")
            || parsed.host().is_none()
            || parsed.fragment().is_some()
            || budget.is_zero()
            || std::time::Instant::now().checked_add(budget).is_none()
        {
            return Err(invalid());
        }
        if parsed.scheme() == "rediss" && rustls::crypto::CryptoProvider::get_default().is_none() {
            // This adapter may be linked together with the S3 feature. Select
            // a provider once for redis-rs if the host has not chosen one.
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        }
        let client = redis::Client::open(url).map_err(|_| invalid())?;
        Ok(Self {
            client,
            manager: OnceCell::new(),
            budget,
        })
    }

    async fn connection(&self) -> redis::RedisResult<ConnectionManager> {
        self.manager
            .get_or_try_init(|| async {
                let options = ConnectionManagerConfig::new()
                    .set_number_of_retries(0)
                    .set_response_timeout(Some(self.budget))
                    .set_connection_timeout(Some(self.budget));
                ConnectionManager::new_with_config(self.client.clone(), options).await
            })
            .await
            .cloned()
    }

    pub(super) async fn get(&self, key: &DigestKey) -> Option<Bytes> {
        timeout(self.budget, async {
            let mut connection = self.connection().await?;
            redis::cmd("GET")
                .arg(cache_key(key))
                .query_async::<Option<Vec<u8>>>(&mut connection)
                .await
        })
        .await
        .ok()?
        .ok()?
        .map(Bytes::from)
    }

    pub(super) async fn store(&self, key: &DigestKey, data: Bytes, ttl: Duration) {
        let _ = timeout(self.budget, async {
            let mut connection = self.connection().await?;
            redis::cmd("SET")
                .arg(cache_key(key))
                .arg(data.as_ref())
                .arg("PX")
                .arg(ttl.as_millis() as i64)
                .query_async::<()>(&mut connection)
                .await
        })
        .await;
    }
}

fn cache_key(key: &DigestKey) -> String {
    format!("nuages:v1:{}", hex::encode(key))
}
