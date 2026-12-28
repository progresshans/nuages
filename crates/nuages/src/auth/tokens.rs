//! Explicitly issued opaque credentials for application-owned JSON services.
//! A selector is a public revocation handle. Only the initial issuance
//! result contains the bearer secret. Requests retain verifier material only.

use super::{Accounts, Actor, Auth, Conn, Dialect, Error, Result, accounts, db, digest, token};
use crate::web::Endpoint;
use std::collections::{BTreeMap, BTreeSet};
use subtle::ConstantTimeEq;

const PREFIX: &str = "nuages_v1_";

#[derive(Clone)]
pub(super) struct Tokens {
    issuer: String,
    site: Option<[u8; 32]>,
    operations: BTreeMap<String, [u8; 32]>,
}

impl Tokens {
    pub(super) fn validate(&self) -> Result<()> {
        if self.issuer.is_empty() || !self.issuer.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Schema(
                "use a stable, nonempty ASCII token issuer without spaces".into(),
            ));
        }
        Ok(())
    }
}

impl Accounts {
    /// Enable trusted token management for this issuer. Use a stable public
    /// identifier specific to this deployment. Each custom JSON route must
    /// independently opt in through [crate::Route::api_token].
    #[must_use]
    pub fn api_tokens(mut self, issuer: &str) -> Self {
        self.tokens = Some(Tokens {
            issuer: issuer.into(),
            site: None,
            operations: BTreeMap::new(),
        });
        self
    }

    pub fn api_tokens_enabled(&self) -> bool {
        self.tokens.is_some()
    }

    pub(crate) fn bind_tokens(&mut self, origin: &str, routes: &[Endpoint]) -> Result<()> {
        let table = self.user_table();
        let mut enabled = routes.iter().filter(|ep| ep.api_token());
        let Some(tokens) = &mut self.tokens else {
            if let Some(ep) = enabled.next() {
                return Err(Error::Schema(format!(
                    "{} requires Accounts::api_tokens",
                    ep.name
                )));
            }
            return Ok(());
        };
        let site = serde_json::to_string(&(&tokens.issuer, origin, table, self.email_login))?;
        tokens.site = Some(digest("api-site", &site));
        tokens.operations.clear();
        for ep in enabled {
            let service = ep.service().ok_or(Error::Internal)?;
            let operation = serde_json::to_string(&(
                &ep.name,
                ep.method.as_str(),
                &ep.path,
                service.lifecycle.version(),
            ))?;
            tokens
                .operations
                .insert(ep.name.clone(), digest("api-operation", &operation));
        }
        Ok(())
    }

    fn token_site(&self) -> Result<(&Tokens, [u8; 32])> {
        let tokens = self.tokens.as_ref().ok_or(Error::Forbidden)?;
        Ok((tokens, tokens.site.ok_or(Error::Forbidden)?))
    }
}

/// A one-time token delivery. Deliberately has no Debug, Clone or Serialize.
#[must_use]
pub struct IssuedToken {
    id: String,
    expires_at: i64,
    secret: String,
}

impl IssuedToken {
    /// Public, non-authenticating handle. Save this for targeted revocation.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Exclusive expiration time, in seconds since the Unix epoch.
    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }

    /// Consume the delivery and pass this value to the intended client once.
    /// Never log it or put it in a URL.
    pub fn into_secret(self) -> String {
        self.secret
    }
}

#[derive(Clone)]
struct Proof {
    selector: [u8; 32],
    verifier: [u8; 32],
    operation: [u8; 32],
}

#[derive(Clone)]
pub(crate) struct TokenAccess {
    proof: Proof,
    pub(crate) actor: Actor,
}

fn selector(value: &str) -> [u8; 32] {
    digest("api-selector", &value[..32])
}

fn valid_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

impl Auth {
    /// Trusted local provisioning. Every operation must be a distinct,
    /// registered bearer-only route. The current account permissions apply
    /// in addition to this ceiling. No HTTP endpoint calls this method.
    pub async fn issue_api_token(
        &self,
        id: i64,
        operations: &[&str],
        lifetime_seconds: u32,
    ) -> Result<IssuedToken> {
        let (tokens, site) = self.config.token_site()?;
        if lifetime_seconds == 0 || operations.is_empty() {
            return Err(Error::Invalid(
                "API tokens require an expiry and named operations",
            ));
        }
        let mut grants = BTreeSet::new();
        for name in operations {
            let key = tokens
                .operations
                .get(*name)
                .ok_or(Error::Invalid("unknown API token operation"))?;
            if !grants.insert(*key) {
                return Err(Error::Invalid("repeated API token operation"));
            }
        }
        let value = token()?;
        let selector = selector(&value);
        let verifier = digest("api-verifier", &value);
        let mut tx = self.pool.begin_write().await?;
        let generation = self
            .lock_active(&mut tx, id)
            .await?
            .ok_or(Error::NotFound)?;
        if self.config.staff_mfa_enabled() && self.actor_by_id(&mut tx, id).await?.is_staff() {
            return Err(Error::Forbidden);
        }
        let now = tx.dialect().now();
        db::query(format!(
            "DELETE FROM nuages_api_token WHERE site_key = ? AND expires_at <= {now}"
        ))
        .bind(site.as_slice())
        .execute(&mut *tx)
        .await?;
        db::query(format!(
            "INSERT INTO nuages_api_token
             (selector, verifier, site_key, user_id, auth_version, expires_at)
             VALUES (?, ?, ?, ?, ?, {now} + ?)"
        ))
        .bind(selector.as_slice())
        .bind(verifier.as_slice())
        .bind(site.as_slice())
        .bind(id)
        .bind(generation)
        .bind(i64::from(lifetime_seconds))
        .execute(&mut *tx)
        .await?;
        for key in grants {
            db::query("INSERT INTO nuages_api_grant (selector, operation_key) VALUES (?, ?)")
                .bind(selector.as_slice())
                .bind(key.as_slice())
                .execute(&mut *tx)
                .await?;
        }
        let expires_at =
            db::query_scalar::<i64>("SELECT expires_at FROM nuages_api_token WHERE selector = ?")
                .bind(selector.as_slice())
                .fetch_one(&mut *tx)
                .await?;
        let event = accounts::audit(&mut tx, Some(id), None, None, "token.issued").await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(IssuedToken {
            id: hex::encode(selector),
            expires_at,
            secret: format!("{PREFIX}{value}"),
        })
    }

    /// Revoke exactly this issuer's token by its public handle. The token row
    /// also serializes revocation with authorized writes using the token.
    pub async fn revoke_api_token(&self, handle: &str) -> Result<()> {
        let (_, site) = self.config.token_site()?;
        if !valid_hex(handle) {
            return Err(Error::Invalid("invalid API token handle"));
        }
        let selector =
            hex::decode(handle).map_err(|_| Error::Invalid("invalid API token handle"))?;
        let mut tx = self.pool.begin_write().await?;
        let id = db::query_scalar::<i64>(format!(
            "SELECT user_id FROM nuages_api_token WHERE selector = ? AND site_key = ?{}",
            tx.dialect().for_update(),
        ))
        .bind(&selector[..])
        .bind(site.as_slice())
        .fetch_one(&mut *tx)
        .await?;
        let removed = db::query("DELETE FROM nuages_api_token WHERE selector = ? AND site_key = ?")
            .bind(selector)
            .bind(site.as_slice())
            .execute(&mut *tx)
            .await?;
        if removed.rows_affected() != 1 {
            return Err(Error::NotFound);
        }
        let event = accounts::audit(&mut tx, Some(id), None, None, "token.revoked").await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(())
    }

    pub(crate) async fn authenticate_token(
        &self,
        operation: &str,
        secret: &str,
    ) -> Result<TokenAccess> {
        let value = secret
            .strip_prefix(PREFIX)
            .filter(|s| valid_hex(s))
            .ok_or(Error::LoginRequired)?;
        let (tokens, _) = self.config.token_site()?;
        let proof = Proof {
            selector: selector(value),
            verifier: digest("api-verifier", value),
            operation: *tokens.operations.get(operation).ok_or(Error::Forbidden)?,
        };
        let mut conn = self.pool.acquire().await?;
        let actor = self.token_actor(&mut conn, &proof).await?;
        Ok(TokenAccess { proof, actor })
    }

    pub(crate) async fn token_actor_on(
        &self,
        conn: &mut Conn,
        access: &TokenAccess,
        write: bool,
    ) -> Result<Actor> {
        let id = access.actor.id;
        if write && conn.dialect() != Dialect::Sqlite {
            // Use the same lock order as session and account changes. The
            // SQLite writer already holds the exclusive write reservation.
            self.lock_active(conn, id)
                .await?
                .ok_or(Error::LoginRequired)?;
            db::query_scalar::<i64>(
                "SELECT user_id FROM nuages_api_token WHERE selector = ? AND user_id = ? FOR UPDATE",
            ).bind(access.proof.selector.as_slice()).bind(id)
                .fetch_optional(&mut *conn).await?.ok_or(Error::LoginRequired)?;
        }
        let current = self.token_actor(conn, &access.proof).await?;
        if current.id != id {
            return Err(Error::LoginRequired);
        }
        Ok(current)
    }

    // A single read snapshot checks the binding, permission generation,
    // operation grant and account state together, including for GET/HEAD.
    async fn token_actor(&self, conn: &mut Conn, proof: &Proof) -> Result<Actor> {
        let (_, site) = self.config.token_site()?;
        let dialect = conn.dialect();
        let group = accounts::group_column(dialect);
        let rows =
            db::query_as::<(Vec<u8>, i64, String, bool, Option<String>, Option<Vec<u8>>)>(format!(
                "SELECT t.verifier, u.id, u.username, u.staff, p.permission, g.operation_key
                 FROM nuages_api_token t
                 JOIN {} u ON u.id = t.user_id AND t.auth_version = u.auth_version
                 LEFT JOIN nuages_api_grant g ON g.selector = t.selector AND g.operation_key = ?
                 LEFT JOIN nuages_membership m ON m.user_id = u.id
                 LEFT JOIN nuages_permission p ON p.{group} = m.{group}
                 WHERE t.selector = ? AND t.site_key = ? AND t.expires_at > {} AND u.active = 1",
                self.users.name(),
                dialect.now()
            ))
            .bind(proof.operation.as_slice())
            .bind(proof.selector.as_slice())
            .bind(site.as_slice())
            .fetch_all(&mut *conn)
            .await?;
        let Some((verifier, id, username, staff, _, grant)) = rows.first() else {
            return Err(Error::LoginRequired);
        };
        if !bool::from(verifier.as_slice().ct_eq(&proof.verifier)) {
            return Err(Error::LoginRequired);
        }
        if grant.is_none() || (*staff && self.config.staff_mfa_enabled()) {
            return Err(Error::Forbidden);
        }
        self.actor(
            conn,
            *id,
            username.clone(),
            *staff,
            rows.into_iter().filter_map(|r| r.4).collect(),
        )
        .await
    }
}
