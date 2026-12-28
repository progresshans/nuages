use super::{Dialect, TxMode};
use crate::{Deadline, Error, Metrics, Result, data::Migrations, deadline::Stop};
use sqlx::pool::PoolConnection;
use sqlx_core::transaction::TransactionManager;

#[cfg(all(test, feature = "sqlite"))]
mod deadline_tests;
use std::{
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

type SqlResult<T> = std::result::Result<T, sqlx::Error>;

/// A project's single connection choice. Connection strings may contain
/// credentials and are never included in diagnostics or migration files.
#[derive(Clone, Default)]
pub struct Database(Option<String>);

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database")
            .field("engine", &self.dialect())
            .finish_non_exhaustive()
    }
}

impl Database {
    /// Select the project-local SQLite file. No server or URL is required.
    pub fn sqlite() -> Self {
        Self::default()
    }

    /// A server URL must include an explicit host and database. TLS always
    /// checks the peer identity. The default driver is never a fallback.
    pub fn from_url(raw: &str) -> Result<Self> {
        let value = Self(Some(raw.into()));
        value.validate()?;
        Ok(value)
    }
    pub(crate) fn dialect(&self) -> Dialect {
        match self.0.as_deref() {
            Some(s) if s.starts_with("postgresql://") || s.starts_with("postgres://") => {
                Dialect::Postgres
            }
            Some(s) if s.starts_with("mysql://") => Dialect::MySql,
            _ => Dialect::Sqlite,
        }
    }
    pub(crate) fn validate(&self) -> Result<()> {
        let enabled = match self.dialect() {
            Dialect::Sqlite => cfg!(feature = "sqlite"),
            Dialect::Postgres => cfg!(feature = "postgres"),
            Dialect::MySql => cfg!(feature = "mysql"),
        };
        if let Some(raw) = self.0.as_deref() {
            if self.dialect() == Dialect::Sqlite {
                if !raw.starts_with("sqlite:///") {
                    return Err(Error::Schema(
                        "expected a PostgreSQL, MySQL or absolute SQLite URL".into(),
                    ));
                }
                self.sqlite_path(Path::new("."))?;
            }
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            if self.dialect() != Dialect::Sqlite {
                validate_server(raw, self.dialect())?;
            }
        }
        if !enabled {
            return Err(Error::Schema(format!(
                "database driver {:?} is disabled. Select its Cargo feature and set DATABASE_URL for a server.",
                self.dialect()
            )));
        }
        Ok(())
    }
    pub(crate) fn sqlite_path(&self, root: &Path) -> Result<PathBuf> {
        let Some(raw) = &self.0 else {
            return Ok(root.join(".local/nuages.sqlite3"));
        };
        let url = url::Url::parse(raw).map_err(|_| Error::Invalid("SQLite URL"))?;
        if url.scheme() != "sqlite"
            || url.host_str().is_some()
            || url.fragment().is_some()
            || !matches!(url.query(), None | Some("mode=rwc"))
        {
            return Err(Error::Schema(
                "use sqlite:///absolute/path with optional mode=rwc".into(),
            ));
        }
        let path = percent_encoding::percent_decode_str(url.path())
            .decode_utf8()
            .map_err(|_| Error::Invalid("SQLite path"))?;
        let file = PathBuf::from(path.as_ref());
        if !file.is_absolute() || file.file_name().is_none() || path.contains('\0') {
            return Err(Error::Invalid("SQLite path"));
        }
        Ok(file)
    }
    /// Match a configured destination without storing credentials or TLS paths.
    /// This cannot distinguish a replacement database at the same location.
    pub(crate) fn backfill_target(&self, root: &Path) -> Result<String> {
        self.backfill_target_using(root, |name| std::env::var(name).ok())
    }

    fn backfill_target_using(
        &self,
        root: &Path,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<String> {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        let engine = self.dialect();
        if engine == Dialect::Sqlite {
            let file = self.sqlite_path(root)?.canonicalize()?;
            digest.update(b"sqlite:");
            digest.update(file.as_os_str().as_encoded_bytes());
        } else {
            let url = url::Url::parse(self.0.as_deref().ok_or(Error::Internal)?)
                .map_err(|_| Error::Invalid("database URL"))?;
            let host = url.host_str().ok_or(Error::Invalid("database host"))?;
            let database = percent_encoding::percent_decode_str(url.path().trim_start_matches('/'))
                .decode_utf8()
                .map_err(|_| Error::Invalid("database name"))?;
            // SQLx starts PostgreSQL options from the environment. An
            // explicit URL port overrides PGPORT; setting the TLS host
            // does not clear the TCP destination supplied by PGHOSTADDR.
            // MySQL starts with port 3306 and uses neither PG override.
            let (port, address) = if engine == Dialect::Postgres {
                let port = url.port().or_else(|| env("PGPORT")?.parse::<u16>().ok());
                let address = env("PGHOSTADDR").and_then(|s| s.parse::<std::net::IpAddr>().ok());
                (port.unwrap_or(5432), address)
            } else {
                (url.port().unwrap_or(3306), None)
            };
            digest.update(serde_json::to_vec(&(
                format!("{engine:?}"),
                host,
                port,
                address,
                database,
            ))?);
        }
        Ok(hex::encode(digest.finalize()))
    }

    pub(crate) fn is_local_default(&self) -> bool {
        self.0.is_none()
    }

    pub(crate) async fn connect(&self, root: &Path, limit: u32, mode: Open) -> Result<Pool> {
        self.validate()?;
        let _ = (root, limit, mode);
        match self.dialect() {
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => {
                use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
                let path = self.sqlite_path(root)?;
                let available = path.try_exists()?;
                if !available && matches!(mode, Open::Start) {
                    return Err(Error::Schema(
                        "run nuages migrations apply before starting the app".into(),
                    ));
                }
                if !available && matches!(mode, Open::Inspect) {
                    return Ok(Pool::Sqlite(
                        SqlitePoolOptions::new()
                            .max_connections(1)
                            .connect("sqlite::memory:")
                            .await?,
                        Metrics::default(),
                    ));
                }
                let options = SqliteConnectOptions::new()
                    .filename(path)
                    .foreign_keys(true)
                    .busy_timeout(Duration::from_secs(5));
                let options = if matches!(mode, Open::Catalog | Open::Adopt) {
                    // Inspect external databases in place. Do not create a
                    // missing DB or change its persistent journal mode.
                    if !available {
                        return Err(Error::Schema("SQLite database does not exist".into()));
                    }
                    let options = options.pragma("trusted_schema", "OFF");
                    if matches!(mode, Open::Catalog) {
                        options.read_only(true).pragma("query_only", "ON")
                    } else {
                        options
                    }
                } else {
                    options
                        .create_if_missing(matches!(mode, Open::Apply))
                        .journal_mode(SqliteJournalMode::Wal)
                };
                Ok(Pool::Sqlite(
                    SqlitePoolOptions::new()
                        .max_connections(limit)
                        .connect_with(options)
                        .await?,
                    Metrics::default(),
                ))
            }
            #[cfg(feature = "postgres")]
            Dialect::Postgres => {
                use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
                let config = self
                    .0
                    .as_deref()
                    .ok_or(Error::Invalid("PostgreSQL URL"))?
                    .parse::<PgConnectOptions>()
                    .map_err(|_| Error::Invalid("PostgreSQL URL"))?
                    .ssl_mode(PgSslMode::VerifyFull);
                if config.get_socket().is_some() {
                    return Err(Error::Invalid("use a PostgreSQL TLS host"));
                }
                // A migration may change a result column or bind type on
                // another connection. Closing just the DDL session leaves
                // old prepared plans on the other migration pool members.
                // Keep statement caching unchanged in application pools.
                let config = match mode {
                    Open::Apply | Open::Adopt => config.statement_cache_capacity(0),
                    _ => config,
                };
                let pool=PgPoolOptions::new().max_connections(limit).acquire_timeout(Duration::from_secs(10))
                    .after_connect(|c,_|Box::pin(async move{
                        sqlx::raw_sql("SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL READ COMMITTED; SET TIME ZONE 'UTC'; SET search_path TO public;").execute(&mut *c).await?;
                        let tls:bool=sqlx::query_scalar("SELECT ssl FROM pg_stat_ssl WHERE pid=pg_backend_pid()").fetch_one(c).await?;
                        if !tls{return Err(sqlx::Error::Protocol("PostgreSQL TLS required".into()))}
                        Ok(())
                    })).connect_with(config).await.map_err(|_|connection_error("PostgreSQL"))?;
                Ok(Pool::Postgres(pool, Metrics::default()))
            }
            #[cfg(feature = "mysql")]
            Dialect::MySql => {
                use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions, MySqlSslMode};
                let config = self
                    .0
                    .as_deref()
                    .ok_or(Error::Invalid("MySQL URL"))?
                    .parse::<MySqlConnectOptions>()
                    .map_err(|_| Error::Invalid("MySQL URL"))?
                    .ssl_mode(MySqlSslMode::VerifyIdentity)
                    .found_rows(true)
                    .charset("utf8mb4");
                if config.get_socket().is_some() {
                    return Err(Error::Invalid("use a MySQL TLS host"));
                }
                let pool=MySqlPoolOptions::new().max_connections(limit).acquire_timeout(Duration::from_secs(10))
                    .after_connect(|c,_|Box::pin(async move{
                        sqlx::query("SET SESSION sql_mode = CONCAT_WS(',', NULLIF(@@SESSION.sql_mode, ''), 'ANSI_QUOTES', 'STRICT_ALL_TABLES'), time_zone = '+00:00', collation_connection = 'utf8mb4_0900_bin', foreign_key_checks = 1").execute(&mut *c).await?;
                        sqlx::query("SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED").execute(&mut *c).await?;
                        let (_,cipher):(String,String)=sqlx::query_as("SHOW SESSION STATUS LIKE 'Ssl_cipher'").fetch_one(c).await?;
                        if cipher.is_empty(){return Err(sqlx::Error::Protocol("MySQL TLS required".into()))}
                        Ok(())
                    })).connect_with(config).await.map_err(|_|connection_error("MySQL"))?;
                Ok(Pool::MySql(pool, Metrics::default()))
            }
            #[allow(unreachable_patterns)]
            _ => Err(Error::Schema("missing database driver".into())),
        }
    }
}

#[cfg(any(feature = "postgres", feature = "mysql"))]
fn validate_server(raw: &str, dialect: Dialect) -> Result<()> {
    let u = url::Url::parse(raw).map_err(|_| Error::Invalid("database URL"))?;
    if u.host_str()
        .is_none_or(|h| h.is_empty() || h.contains(['%', '/', '\\']))
        || u.username().is_empty()
        || u.path().trim_matches('/').is_empty()
        || u.path().trim_start_matches('/').contains('/')
        || u.fragment().is_some()
    {
        return Err(Error::Schema(
            "database URL requires a TLS host, explicit user and database".into(),
        ));
    }
    let mut ca = false;
    let mut mode = false;
    for (key, value) in u.query_pairs() {
        match (key.as_ref(), dialect) {
            ("sslmode" | "ssl-mode", _)
                if !mode
                    && match dialect {
                        Dialect::Postgres => value.eq_ignore_ascii_case("verify-full"),
                        Dialect::MySql => {
                            value.eq_ignore_ascii_case("verify_identity")
                                || value.eq_ignore_ascii_case("verify-identity")
                        }
                        _ => false,
                    } =>
            {
                mode = true
            }
            ("sslrootcert" | "ssl-root-cert" | "ssl-ca", Dialect::Postgres)
            | ("ssl-ca" | "sslca", Dialect::MySql)
                if !ca && !value.is_empty() =>
            {
                ca = true
            }
            _ => {
                return Err(Error::Schema(
                    "use a verified database URL with a single TLS mode and optional CA path"
                        .into(),
                ));
            }
        }
    }
    Ok(())
}
#[cfg(any(feature = "postgres", feature = "mysql"))]
fn connection_error(engine: &str) -> Error {
    Error::Schema(format!(
        "unable to connect to {engine}. Check the host, verified TLS certificate, credentials and database access."
    ))
}

#[derive(Clone, Copy)]
pub(crate) enum Open {
    Catalog,
    Adopt,
    Inspect,
    Apply,
    Start,
}

#[derive(Clone)]
pub(crate) enum Pool {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::SqlitePool, Metrics),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::PgPool, Metrics),
    #[cfg(feature = "mysql")]
    MySql(sqlx::MySqlPool, Metrics),
}

// SQLx tracks nesting depth, which can outlive a server-side rollback.
// SQLite notifications run on its worker thread, so this belongs to the
// transaction lease and is shared with the worker only through a Weak.
pub(crate) struct TransactionState {
    deadline: Option<Deadline>,
    aborted: AtomicBool,
    // Only a server-reported serialization failure or deadlock qualifies.
    // Unavailable by itself can also mean a pool, lock or application error.
    restart: AtomicBool,
}

impl TransactionState {
    fn new(deadline: Option<&Deadline>) -> Arc<Self> {
        Arc::new(Self {
            deadline: deadline.cloned(),
            aborted: AtomicBool::new(false),
            restart: AtomicBool::new(false),
        })
    }
    fn abort(&self) {
        self.aborted.store(true, Ordering::Release);
    }
}

pub(crate) enum Lease<D: sqlx::Database> {
    Connection(PoolConnection<D>),
    Transaction(PoolConnection<D>, Arc<TransactionState>),
    #[cfg(all(test, feature = "sqlite"))]
    Raw(D::Connection),
}
impl<D: sqlx::Database> Lease<D> {
    pub(super) fn inner(&mut self) -> &mut D::Connection {
        match self {
            Self::Connection(c) => c,
            Self::Transaction(t, _) => t,
            #[cfg(all(test, feature = "sqlite"))]
            Self::Raw(c) => c,
        }
    }
    // A backfill step holds the engine's migration lock and updates rows
    // on this exact transaction. Session locks must not reach the next user.
    #[cfg(any(feature = "sqlite", feature = "postgres"))]
    pub(crate) fn maintenance(&mut self) -> SqlResult<&mut D::Connection> {
        match self {
            Self::Transaction(c, state) if state.deadline.is_none() => {
                c.close_on_drop();
                Ok(c)
            }
            _ => Err(sqlx::Error::Protocol(
                "dedicated transaction required".into(),
            )),
        }
    }

    fn discard(self) {
        match self {
            Self::Connection(conn) | Self::Transaction(conn, _) => drop(conn.detach()),
            #[cfg(all(test, feature = "sqlite"))]
            Self::Raw(_) => {}
        }
    }
    fn start_rollback(&mut self) {
        if let Self::Transaction(c, _) = self
            && D::TransactionManager::get_transaction_depth(c) > 0
        {
            D::TransactionManager::start_rollback(c);
        }
    }
    async fn begin(&mut self, statement: Option<sqlx::SqlStr>) -> SqlResult<()> {
        D::TransactionManager::begin(self.inner(), statement).await
    }
    async fn finish(&mut self, commit: bool) -> SqlResult<()> {
        match self {
            Self::Transaction(t, _) => {
                if commit {
                    D::TransactionManager::commit(t).await
                } else {
                    D::TransactionManager::rollback(t).await
                }
            }
            _ => Err(sqlx::Error::Protocol("missing active transaction".into())),
        }
    }
}

pub(crate) enum Conn {
    #[cfg(feature = "sqlite")]
    Sqlite(Lease<sqlx::Sqlite>),
    #[cfg(feature = "postgres")]
    Postgres(Lease<sqlx::Postgres>),
    #[cfg(feature = "mysql")]
    MySql(Lease<sqlx::MySql>),
    Interrupted(Dialect, Stop),
}
pub(crate) struct Tx(Conn);

impl Drop for Tx {
    fn drop(&mut self) {
        match &mut self.0 {
            #[cfg(feature = "sqlite")]
            Conn::Sqlite(c) => {
                // Dropping the only strong owner makes the rollback hook
                // inert. A stale progress handler would interrupt new work,
                // so a timed transaction must discard its worker on drop.
                if let Lease::Transaction(pool, state) = c
                    && state.deadline.is_some()
                    && sqlx::sqlite::SqliteTransactionManager::get_transaction_depth(pool) > 0
                {
                    pool.close_on_drop();
                }
                c.start_rollback();
            }
            #[cfg(feature = "postgres")]
            Conn::Postgres(c) => c.start_rollback(),
            #[cfg(feature = "mysql")]
            Conn::MySql(c) => c.start_rollback(),
            Conn::Interrupted(..) => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Phase {
    Begin,
    Statement,
    Stream,
    Commit,
    Rollback,
}

// While a driver future is pending the lease cannot safely be returned.
// This guard also handles a caller dropping the future without signalling
// cancellation. Detach before dropping the driver, releasing the pool slot.
struct Flight<'a> {
    conn: &'a mut Conn,
    interrupted: Option<Stop>,
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        if let Some(reason) = self.interrupted {
            self.conn.interrupt(reason);
        }
    }
}
impl Deref for Tx {
    type Target = Conn;
    fn deref(&self) -> &Conn {
        &self.0
    }
}
impl DerefMut for Tx {
    fn deref_mut(&mut self) -> &mut Conn {
        &mut self.0
    }
}

impl Tx {
    #[cfg(feature = "mysql")]
    pub(crate) async fn begin_locked_mysql(conn: PoolConnection<sqlx::MySql>) -> SqlResult<Self> {
        // The caller acquired a session-scoped DDL lock on this dedicated
        // connection before opening the data transaction.
        let mut lease = Lease::Transaction(conn, TransactionState::new(None));
        lease.begin(None).await?;
        Ok(Self(Conn::MySql(lease)))
    }

    // SQLx's transaction manager tracks the outer transaction. These local
    // savepoints must not change its depth, so a drop rolls back everything.
    async fn control(&mut self, verb: &'static str, depth: u32) -> SqlResult<()> {
        use sqlx::Executor;
        let sql = sqlx::raw_sql(sqlx::AssertSqlSafe(format!("{verb} nuages_sp_{depth}")));
        self.0
            .run(Phase::Statement, async move |conn| match conn {
                #[cfg(feature = "sqlite")]
                Conn::Sqlite(c) => c.inner().execute(sql).await.map(drop),
                #[cfg(feature = "postgres")]
                Conn::Postgres(c) => c.inner().execute(sql).await.map(drop),
                #[cfg(feature = "mysql")]
                Conn::MySql(c) => c.inner().execute(sql).await.map(drop),
                Conn::Interrupted(_, reason) => Err((*reason).into()),
            })
            .await
    }

    pub(crate) async fn savepoint(&mut self, depth: u32) -> SqlResult<()> {
        self.ensure_active()?;
        self.control("SAVEPOINT", depth).await
    }

    pub(crate) async fn release(&mut self, depth: u32) -> SqlResult<()> {
        self.control("RELEASE SAVEPOINT", depth).await
    }

    pub(crate) async fn rollback_to(&mut self, depth: u32) -> SqlResult<()> {
        self.control("ROLLBACK TO SAVEPOINT", depth).await?;
        self.release(depth).await?;
        // PostgreSQL allows recovery only at a savepoint which preceded
        // the error. A full InnoDB/SQLite rollback cannot be recovered here.
        #[cfg(feature = "postgres")]
        if let Conn::Postgres(Lease::Transaction(_, state)) = &self.0 {
            state.aborted.store(false, Ordering::Release);
        }
        Ok(())
    }

    async fn finish(mut self, commit: bool) -> SqlResult<()> {
        #[cfg(feature = "sqlite")]
        if matches!(&self.0, Conn::Sqlite(Lease::Transaction(..))) {
            self.0
                .run(Phase::Statement, async |conn| {
                    if let Conn::Sqlite(c) = conn {
                        let mut handle = c.inner().lock_handle().await?;
                        handle.remove_progress_handler();
                        handle.remove_rollback_hook();
                    }
                    Ok::<_, sqlx::Error>(())
                })
                .await?;
        }
        let phase = if commit {
            Phase::Commit
        } else {
            Phase::Rollback
        };
        self.0
            .run(phase, async move |conn| match conn {
                #[cfg(feature = "sqlite")]
                Conn::Sqlite(c) => c.finish(commit).await,
                #[cfg(feature = "postgres")]
                Conn::Postgres(c) => c.finish(commit).await,
                #[cfg(feature = "mysql")]
                Conn::MySql(c) => c.finish(commit).await,
                Conn::Interrupted(_, reason) => Err((*reason).into()),
            })
            .await
    }
    pub(crate) async fn commit(mut self) -> SqlResult<()> {
        self.ensure_active()?;
        self.finish(true).await
    }
    pub(crate) async fn rollback(self) -> SqlResult<()> {
        self.finish(false).await
    }
}

impl Conn {
    // The first observed interruption belongs to the lease. Repeated calls
    // must keep that reason, even after the deadline's owner cancels it.
    pub(crate) fn interrupt(&mut self, reason: Stop) -> Stop {
        if let Self::Interrupted(_, first) = self {
            return *first;
        }
        // Dropping an enclosing future can preempt the driver's own timer.
        // Never replace an uncertain COMMIT with a known cancellation.
        let reason = match reason {
            Stop::Cancelled => self
                .transaction_state()
                .and_then(|s| s.deadline.as_ref())
                .and_then(Deadline::stopped)
                .unwrap_or(reason),
            _ => reason,
        };
        let stopped = Self::Interrupted(self.dialect(), reason);
        match std::mem::replace(self, stopped) {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(c) => c.discard(),
            #[cfg(feature = "postgres")]
            Self::Postgres(c) => c.discard(),
            #[cfg(feature = "mysql")]
            Self::MySql(c) => c.discard(),
            Self::Interrupted(..) => {}
        }
        reason
    }

    // Some public operations do no I/O. Discard a stopped lease and free
    // its pool slot here too, even if the caller keeps the handle.
    pub(crate) fn check_deadline(&mut self) -> std::result::Result<(), Stop> {
        if let Some(reason) = self.deadline()?.and_then(Deadline::stopped) {
            return Err(self.interrupt(reason));
        }
        Ok(())
    }

    // SQLite's deferred BEGIN and PostgreSQL's REPEATABLE READ take
    // their read view at the first query. A local snapshot has no session
    // lookup, so establish that view before returning it to the caller.
    pub(crate) async fn pin_snapshot(&mut self) -> SqlResult<()> {
        let sql = match self.dialect() {
            Dialect::Sqlite => "SELECT 1 FROM main.sqlite_schema LIMIT 1",
            Dialect::Postgres => "SELECT 1",
            Dialect::MySql => return Ok(()),
        };
        super::query(sql).execute(self).await?;
        Ok(())
    }

    fn transaction_state(&self) -> Option<&Arc<TransactionState>> {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(Lease::Transaction(_, state)) => Some(state),
            #[cfg(feature = "postgres")]
            Self::Postgres(Lease::Transaction(_, state)) => Some(state),
            #[cfg(feature = "mysql")]
            Self::MySql(Lease::Transaction(_, state)) => Some(state),
            _ => None,
        }
    }

    pub(crate) fn transaction_token(&self) -> Result<std::sync::Weak<TransactionState>> {
        self.transaction_state()
            .map(Arc::downgrade)
            .ok_or(Error::Storage)
    }

    pub(crate) fn restart_required(&self) -> bool {
        self.transaction_state()
            .is_some_and(|s| s.restart.load(Ordering::Acquire))
    }

    pub(crate) fn aborted(&self) -> bool {
        self.transaction_state()
            .is_some_and(|s| s.aborted.load(Ordering::Acquire))
    }

    pub(super) fn ensure_active(&mut self) -> SqlResult<()> {
        self.check_deadline()?;
        if self.aborted() {
            return Err(sqlx::Error::Protocol("transaction already aborted".into()));
        }
        Ok(())
    }

    // Caller-side validation, missing rows and decode errors do not abort
    // the database transaction. Only observe actual database errors here.
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    pub(super) async fn statement_failed(&mut self, error: &sqlx::Error) {
        if !matches!(error, sqlx::Error::Database(_)) {
            return;
        }
        // COMMIT in this state can reply with a successful ROLLBACK.
        #[cfg(feature = "postgres")]
        if let Self::Postgres(Lease::Transaction(_, state)) = self {
            if error
                .as_database_error()
                .is_some_and(|db| matches!(db.code().as_deref(), Some("40001" | "40P01")))
            {
                state.restart.store(true, Ordering::Release);
            }
            state.abort();
        }
        #[cfg(feature = "mysql")]
        if let Self::MySql(Lease::Transaction(conn, state)) = self {
            use sqlx::Executor;
            // InnoDB always rolls back a deadlock victim. Other errors
            // (including lock wait timeouts) depend on server settings.
            // A savepoint created outside a transaction cannot be released.
            let deadlock = error
                .as_database_error()
                .and_then(|db| db.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>())
                .is_some_and(|db| db.number() == 1213);
            if deadlock {
                state.restart.store(true, Ordering::Release);
                state.abort();
                return;
            }
            if (&mut **conn)
                .execute(sqlx::raw_sql("SAVEPOINT nuages_sp_0"))
                .await
                .is_err()
                || (&mut **conn)
                    .execute(sqlx::raw_sql("RELEASE SAVEPOINT nuages_sp_0"))
                    .await
                    .is_err()
            {
                state.abort();
            }
        }
    }

    pub(crate) fn deadline(&self) -> std::result::Result<Option<&Deadline>, Stop> {
        if let Self::Interrupted(_, reason) = self {
            return Err(*reason);
        }
        Ok(self.transaction_state().and_then(|s| s.deadline.as_ref()))
    }

    pub(super) async fn run<T, E: From<Stop>>(
        &mut self,
        phase: Phase,
        work: impl AsyncFnOnce(&mut Self) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        let deadline = self.deadline()?.cloned();
        let mut flight = Flight {
            conn: self,
            interrupted: Some(Stop::Cancelled),
        };
        let mut started = false;
        let result = {
            let operation = std::pin::pin!(async {
                started = true;
                work(&mut *flight.conn).await
            });
            match &deadline {
                Some(limit) => limit.wait(operation).await,
                None => Ok(operation.await),
            }
        };
        match result {
            Ok(output) => {
                // SQLite can report its progress interrupt before the timer
                // wakes the task. Preserve the caller's reason on this path.
                if phase != Phase::Commit
                    && phase != Phase::Rollback
                    && let Some(reason) = deadline.as_ref().and_then(Deadline::stopped)
                {
                    flight.interrupted = Some(reason);
                    return Err(reason.into());
                }
                // A completed ordinary statement error can be recovered by
                // the caller's savepoint. An unfinished cursor cannot.
                if output.is_ok() || phase == Phase::Statement {
                    flight.interrupted = None;
                }
                output
            }
            Err(stop) => {
                let reason = if phase == Phase::Commit && started {
                    Stop::CommitUnknown
                } else {
                    stop
                };
                flight.interrupted = Some(reason);
                Err(reason.into())
            }
        }
    }

    pub(crate) fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(_) => Dialect::Sqlite,
            #[cfg(feature = "postgres")]
            Self::Postgres(_) => Dialect::Postgres,
            #[cfg(feature = "mysql")]
            Self::MySql(_) => Dialect::MySql,
            Self::Interrupted(dialect, _) => *dialect,
        }
    }
    #[cfg(feature = "images")]
    pub(crate) fn is_in_transaction(&self) -> bool {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(c) => matches!(c, Lease::Transaction(..)),
            #[cfg(feature = "postgres")]
            Self::Postgres(c) => matches!(c, Lease::Transaction(..)),
            #[cfg(feature = "mysql")]
            Self::MySql(c) => matches!(c, Lease::Transaction(..)),
            Self::Interrupted(..) => false,
        }
    }
    #[cfg(all(test, feature = "sqlite"))]
    pub(crate) fn sqlite(&mut self) -> &mut sqlx::SqliteConnection {
        #[allow(irrefutable_let_patterns)]
        if let Self::Sqlite(c) = self {
            return c.inner();
        }
        panic!("expected SQLite test connection")
    }
}
#[cfg(all(test, feature = "sqlite"))]
impl From<sqlx::SqliteConnection> for Conn {
    fn from(c: sqlx::SqliteConnection) -> Self {
        Self::Sqlite(Lease::Raw(c))
    }
}
#[cfg(all(test, feature = "sqlite"))]
impl From<sqlx::SqlitePool> for Pool {
    fn from(c: sqlx::SqlitePool) -> Self {
        Self::Sqlite(c, Metrics::default())
    }
}

impl Pool {
    pub(crate) fn metrics(&self) -> &Metrics {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(_, metrics) => metrics,
            #[cfg(feature = "postgres")]
            Self::Postgres(_, metrics) => metrics,
            #[cfg(feature = "mysql")]
            Self::MySql(_, metrics) => metrics,
        }
    }

    pub(crate) fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(_, _) => Dialect::Sqlite,
            #[cfg(feature = "postgres")]
            Self::Postgres(_, _) => Dialect::Postgres,
            #[cfg(feature = "mysql")]
            Self::MySql(_, _) => Dialect::MySql,
        }
    }
    pub(crate) async fn acquire(&self) -> SqlResult<Conn> {
        super::check_lease()?;
        Ok(match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(p, metrics) => Conn::Sqlite(Lease::Connection(
                metrics.database().start().finish(p.acquire().await)?,
            )),
            #[cfg(feature = "postgres")]
            Self::Postgres(p, metrics) => Conn::Postgres(Lease::Connection(
                metrics.database().start().finish(p.acquire().await)?,
            )),
            #[cfg(feature = "mysql")]
            Self::MySql(p, metrics) => Conn::MySql(Lease::Connection(
                metrics.database().start().finish(p.acquire().await)?,
            )),
        })
    }
    pub(crate) async fn begin(&self) -> SqlResult<Tx> {
        self.begin_with(TxMode::Read, None).await
    }
    pub(crate) async fn begin_write(&self) -> SqlResult<Tx> {
        self.begin_with(TxMode::Write, None).await
    }

    pub(crate) async fn begin_with(
        &self,
        mode: TxMode,
        deadline: Option<&Deadline>,
    ) -> SqlResult<Tx> {
        super::check_lease()?;
        let acquire = async {
            Ok::<_, sqlx::Error>(match self {
                #[cfg(feature = "sqlite")]
                Self::Sqlite(p, metrics) => Conn::Sqlite(Lease::Transaction(
                    metrics.database().start().finish(p.acquire().await)?,
                    TransactionState::new(deadline),
                )),
                #[cfg(feature = "postgres")]
                Self::Postgres(p, metrics) => Conn::Postgres(Lease::Transaction(
                    metrics.database().start().finish(p.acquire().await)?,
                    TransactionState::new(deadline),
                )),
                #[cfg(feature = "mysql")]
                Self::MySql(p, metrics) => Conn::MySql(Lease::Transaction(
                    metrics.database().start().finish(p.acquire().await)?,
                    TransactionState::new(deadline),
                )),
            })
        };
        let mut conn = match deadline {
            Some(limit) => limit.wait(acquire).await??,
            None => acquire.await?,
        };
        let begin = match (self.dialect(), mode) {
            (Dialect::Sqlite, TxMode::Write) => Some("BEGIN IMMEDIATE"),
            (Dialect::Postgres, TxMode::Snapshot) => {
                Some("BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            }
            (Dialect::MySql, TxMode::Snapshot) => {
                Some("START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY")
            }
            _ => None,
        }
        .map(sqlx::SqlStr::from_static);
        conn.run(Phase::Begin, async move |conn| match conn {
            #[cfg(feature = "sqlite")]
            Conn::Sqlite(c) => {
                // BEGIN drains any rollback queued by a former borrower.
                // Only install this transaction's hooks after that barrier.
                c.begin(begin).await?;
                if let Lease::Transaction(pool, state) = c {
                    let mut handle = pool.lock_handle().await?;
                    let active = Arc::downgrade(state);
                    handle.set_rollback_hook(move || {
                        if let Some(state) = active.upgrade() {
                            state.abort();
                        }
                    });
                    if state.deadline.is_some() {
                        // Dropping the waiting future cannot stop the worker's sqlite3_step.
                        let active = Arc::downgrade(state);
                        handle.set_progress_handler(1_000, move || {
                            active.upgrade().is_some_and(|s| {
                                s.deadline
                                    .as_ref()
                                    .is_some_and(|limit| limit.stopped().is_none())
                            })
                        });
                    }
                }
                Ok::<_, sqlx::Error>(())
            }
            #[cfg(feature = "postgres")]
            Conn::Postgres(c) => c.begin(begin).await,
            #[cfg(feature = "mysql")]
            Conn::MySql(c) => {
                if mode == TxMode::Snapshot {
                    // SET TRANSACTION applies only to the next transaction.
                    // Keep both statements in this single Begin flight so
                    // an error or cancellation discards the pending setting.
                    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                        .execute(c.inner())
                        .await?;
                }
                c.begin(begin).await
            }
            Conn::Interrupted(_, reason) => Err((*reason).into()),
        })
        .await?;
        Ok(Tx(conn))
    }

    pub(crate) async fn close(&self) {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(p, _) => p.close().await,
            #[cfg(feature = "postgres")]
            Self::Postgres(p, _) => p.close().await,
            #[cfg(feature = "mysql")]
            Self::MySql(p, _) => p.close().await,
        }
    }

    pub(crate) async fn migration_status(
        &self,
        m: &Migrations,
    ) -> Result<crate::data::MigrationStatus> {
        // Keep each driver's inspection future off the caller's stack.
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(pool, _) => {
                let mut c = pool.acquire().await?;
                Box::pin(m.status(&mut c)).await
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(pool, _) => {
                let mut c = pool.acquire().await?;
                Box::pin(m.status_pg(&mut c)).await
            }
            #[cfg(feature = "mysql")]
            Self::MySql(pool, _) => {
                let mut c = pool.acquire().await?;
                c.close_on_drop();
                Box::pin(m.status_mysql(&mut c)).await
            }
        }
    }

    pub(crate) async fn migrate(&self, m: &Migrations, command: &str) -> Result<String> {
        if command == "status" {
            return Ok(Box::pin(self.migration_status(m)).await?.to_string());
        }
        Ok(self.migrate_with_tip(m, command).await?.0)
    }

    /// A forward plan or successful apply reports whether its validated
    /// installation order reaches the complete schema. Never lend a
    /// cancelled migration session back to a request.
    pub(crate) async fn migrate_with_tip(
        &self,
        m: &Migrations,
        command: &str,
    ) -> Result<(String, bool)> {
        macro_rules! apply {
            ($p:expr,$apply:ident,$plan:ident,$check:ident,$revert:ident,$reverse:ident) => {{
                // Keep the largest driver-specific plan, check or apply
                // future out of every caller, including application startup.
                // This owns the same lease and never spawns a separate task.
                Box::pin(async {
                    let mut c = $p.acquire().await?;
                    if self.dialect() == Dialect::MySql || matches!(command, "apply" | "revert") {
                        // A cancelled SQLite rewrite may still have foreign keys
                        // disabled. MySQL's advisory lock lives for the session.
                        c.close_on_drop();
                    }
                    match command {
                        "apply" => {
                            let (count, complete) = m.$apply(&mut c).await?;
                            Ok((format!("Applied {count} migration(s)."), complete))
                        }
                        "revert" if m.app_unapply() => {
                            let (count, _) = m.$apply(&mut c).await?;
                            Ok((format!("Unapplied {count} app migration(s)."), false))
                        }
                        "plan-reverse" if m.app_unapply() => Ok((m.$plan(&mut c).await?.0, false)),
                        "revert" => Ok((
                            format!("Reverted {} migration(s).", m.$revert(&mut c).await?),
                            false,
                        )),
                        "plan-reverse" => Ok((m.$reverse(&mut c).await?, false)),
                        "plan" => m.$plan(&mut c).await,
                        "check" => m.$check(&mut c).await.map(|()| (String::new(), false)),
                        _ => Err(Error::Invalid("migration command")),
                    }
                })
                .await
            }};
        }
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(p, _) => {
                apply!(p, apply_sqlite, plan, check, revert, plan_reverse)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(p, _) => {
                apply!(p, apply_pg, plan_pg, check_pg, revert_pg, plan_reverse_pg)
            }
            #[cfg(feature = "mysql")]
            Self::MySql(p, _) => apply!(
                p,
                apply_mysql,
                plan_mysql,
                check_mysql,
                revert_mysql,
                plan_reverse_mysql
            ),
        }
    }

    #[cfg(all(test, feature = "sqlite"))]
    pub(crate) fn sqlite(&self) -> &sqlx::SqlitePool {
        #[allow(irrefutable_let_patterns)]
        if let Self::Sqlite(p, _) = self {
            return p;
        }
        panic!("expected SQLite test pool")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backfill_target_tracks_driver_routing_without_credentials() -> Result<()> {
        // Simulate separate processes without changing the test runner's env.
        let target = |raw: &str, port: &str, address: &str| {
            Database(Some(raw.to_owned())).backfill_target_using(Path::new("."), |key| match key {
                "PGPORT" => Some(port.to_owned()),
                "PGHOSTADDR" => Some(address.to_owned()),
                _ => None,
            })
        };
        let pg = "postgres://writer:one@db.example/app";
        let explicit = "postgresql://other:two@db.example:5444/%61pp?sslmode=verify-full";
        let default = target(pg, "", "")?;
        let alternate = target(pg, "5444", "")?;
        assert_ne!(default, alternate);
        assert_eq!(alternate, target(explicit, "5432", "")?);
        assert_ne!(alternate, target(explicit, "5432", "192.0.2.10")?);
        assert_ne!(
            target(pg, "5444", "192.0.2.10")?,
            target(pg, "5444", "192.0.2.11")?
        );
        assert_eq!(
            target(pg, "5444", "2001:db8::1")?,
            target(explicit, "", "2001:0db8::1")?
        );
        assert_ne!(
            default,
            target("postgres://writer@db.example/other", "", "")?
        );
        assert_ne!(
            default,
            target("postgres://writer@alt.example/app", "", "")?
        );

        let mysql = "mysql://writer:one@db.example/app";
        assert_eq!(
            target(mysql, "", "")?,
            target(
                "mysql://other:two@db.example:3306/app?ssl-ca=/example",
                "5444",
                "192.0.2.10"
            )?
        );
        assert_ne!(
            target(mysql, "", "")?,
            target("mysql://writer@db.example:3310/app", "", "")?
        );
        assert_ne!(
            default,
            target("mysql://writer@db.example:5432/app", "", "")?
        );
        Ok(())
    }

    #[test]
    fn a_database_choice_never_downgrades_or_prints_credentials() {
        for raw in [
            "postgres://writer:demo@db.example/app?sslmode=disable",
            "postgresql://writer:demo@db.example/app?sslmode=verify-full&sslmode=prefer",
            "postgres://writer:demo@db.example/app?host=untrusted",
            "postgres://writer:demo@db.example/app?hostaddr=192.0.2.10",
            "postgres://writer:demo@db.example/app?port=5433",
            "postgres://writer:demo@db.example/app?dbname=other",
            "mysql://writer:demo@db.example/app?ssl-mode=REQUIRED",
            "mysql://writer:demo@db.example/app?socket=/tmp/untrusted",
            "mysql://writer:demo@db.example/",
            "sqlite://relative-file",
            "sqlite:///path/to/board.sqlite?mode=ro",
            "unknown://writer:demo@db.example/app",
        ] {
            let failure = Database::from_url(raw).unwrap_err();
            assert!(!format!("{failure:?}").contains("demo"));
        }
        for (raw, enabled) in [
            (
                "postgresql://writer:demo@db.example/app?sslmode=verify-full",
                cfg!(feature = "postgres"),
            ),
            (
                "mysql://writer:demo@db.example/app?ssl-mode=VERIFY_IDENTITY",
                cfg!(feature = "mysql"),
            ),
            ("sqlite:///tmp/demo", cfg!(feature = "sqlite")),
        ] {
            let result = Database::from_url(raw);
            assert_eq!(result.is_ok(), enabled);
            assert!(!format!("{result:?}").contains("demo"));
        }
    }
}
