use super::Dialect;
use crate::{Error, Result, data::Migrations};
use sqlx::pool::PoolConnection;
use std::{
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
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
                    ));
                }
                let options = SqliteConnectOptions::new()
                    .filename(path)
                    .foreign_keys(true)
                    .create_if_missing(matches!(mode, Open::Apply))
                    .journal_mode(SqliteJournalMode::Wal)
                    .busy_timeout(Duration::from_secs(5));
                Ok(Pool::Sqlite(
                    SqlitePoolOptions::new()
                        .max_connections(limit)
                        .connect_with(options)
                        .await?,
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
                let pool=PgPoolOptions::new().max_connections(limit).acquire_timeout(Duration::from_secs(10))
                    .after_connect(|c,_|Box::pin(async move{
                        sqlx::raw_sql("SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL READ COMMITTED; SET TIME ZONE 'UTC'; SET search_path TO public;").execute(&mut *c).await?;
                        let tls:bool=sqlx::query_scalar("SELECT ssl FROM pg_stat_ssl WHERE pid=pg_backend_pid()").fetch_one(c).await?;
                        if !tls{return Err(sqlx::Error::Protocol("PostgreSQL TLS required".into()))}
                        Ok(())
                    })).connect_with(config).await.map_err(|_|connection_error("PostgreSQL"))?;
                Ok(Pool::Postgres(pool))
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
                Ok(Pool::MySql(pool))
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
    Inspect,
    Apply,
    Start,
}

#[derive(Clone)]
pub(crate) enum Pool {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::SqlitePool),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::PgPool),
    #[cfg(feature = "mysql")]
    MySql(sqlx::MySqlPool),
}

pub(crate) enum Lease<D: sqlx::Database> {
    Connection(PoolConnection<D>),
    Transaction(sqlx::Transaction<'static, D>),
    #[cfg(all(test, feature = "sqlite"))]
    Raw(D::Connection),
}
impl<D: sqlx::Database> Lease<D> {
    pub(super) fn inner(&mut self) -> &mut D::Connection {
        match self {
            Self::Connection(c) => c,
            Self::Transaction(t) => t,
            #[cfg(all(test, feature = "sqlite"))]
            Self::Raw(c) => c,
        }
    }
    async fn finish(self, commit: bool) -> SqlResult<()> {
        match self {
            Self::Transaction(t) => {
                if commit {
                    t.commit().await
                } else {
                    t.rollback().await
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
}
pub(crate) struct Tx(Conn);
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
    // The SQLx transaction owns the outer BEGIN/COMMIT. Issue the three
    // nested controls as text on that same connection, so dropping SQLx's
    // transaction still rolls back everything even with an open savepoint.
    async fn control(&mut self, verb: &'static str, depth: u32) -> SqlResult<()> {
        use sqlx::Executor;
        let sql = sqlx::raw_sql(sqlx::AssertSqlSafe(format!("{verb} nuages_sp_{depth}")));
        match &mut self.0 {
            #[cfg(feature = "sqlite")]
            Conn::Sqlite(c) => c.inner().execute(sql).await.map(drop),
            #[cfg(feature = "postgres")]
            Conn::Postgres(c) => c.inner().execute(sql).await.map(drop),
            #[cfg(feature = "mysql")]
            Conn::MySql(c) => c.inner().execute(sql).await.map(drop),
        }
    }

    pub(crate) async fn savepoint(&mut self, depth: u32) -> SqlResult<()> {
        self.control("SAVEPOINT", depth).await
    }

    pub(crate) async fn release(&mut self, depth: u32) -> SqlResult<()> {
        self.control("RELEASE SAVEPOINT", depth).await
    }

    pub(crate) async fn rollback_to(&mut self, depth: u32) -> SqlResult<()> {
        self.control("ROLLBACK TO SAVEPOINT", depth).await?;
        self.release(depth).await
    }

    /// A swallowed statement error can leave PostgreSQL aborted (COMMIT
    /// then reports a successful ROLLBACK), or InnoDB outside a transaction.
    /// Verify the transaction still accepts work before committing callbacks.
    pub(crate) async fn check_for_hooks(&mut self) -> SqlResult<()> {
        match self.dialect() {
            Dialect::Sqlite => Ok(()),
            Dialect::Postgres => {
                super::query("SELECT 1").execute(self).await?;
                Ok(())
            }
            Dialect::MySql => {
                self.savepoint(0).await?;
                self.release(0).await
            }
        }
    }

    async fn finish(self, commit: bool) -> SqlResult<()> {
        match self.0 {
            #[cfg(feature = "sqlite")]
            Conn::Sqlite(c) => c.finish(commit).await,
            #[cfg(feature = "postgres")]
            Conn::Postgres(c) => c.finish(commit).await,
            #[cfg(feature = "mysql")]
            Conn::MySql(c) => c.finish(commit).await,
        }
    }
    pub(crate) async fn commit(self) -> SqlResult<()> {
        self.finish(true).await
    }
    pub(crate) async fn rollback(self) -> SqlResult<()> {
        self.finish(false).await
    }
}

impl Conn {
    pub(crate) fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(_) => Dialect::Sqlite,
            #[cfg(feature = "postgres")]
            Self::Postgres(_) => Dialect::Postgres,
            #[cfg(feature = "mysql")]
            Self::MySql(_) => Dialect::MySql,
        }
    }
    #[cfg(feature = "images")]
    pub(crate) fn is_in_transaction(&self) -> bool {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(c) => matches!(c, Lease::Transaction(_)),
            #[cfg(feature = "postgres")]
            Self::Postgres(c) => matches!(c, Lease::Transaction(_)),
            #[cfg(feature = "mysql")]
            Self::MySql(c) => matches!(c, Lease::Transaction(_)),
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
        Self::Sqlite(c)
    }
}

impl Pool {
    pub(crate) fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(_) => Dialect::Sqlite,
            #[cfg(feature = "postgres")]
            Self::Postgres(_) => Dialect::Postgres,
            #[cfg(feature = "mysql")]
            Self::MySql(_) => Dialect::MySql,
        }
    }
    pub(crate) async fn acquire(&self) -> SqlResult<Conn> {
        Ok(match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(p) => Conn::Sqlite(Lease::Connection(p.acquire().await?)),
            #[cfg(feature = "postgres")]
            Self::Postgres(p) => Conn::Postgres(Lease::Connection(p.acquire().await?)),
            #[cfg(feature = "mysql")]
            Self::MySql(p) => Conn::MySql(Lease::Connection(p.acquire().await?)),
        })
    }
    pub(crate) async fn begin(&self) -> SqlResult<Tx> {
        Ok(Tx(match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(p) => Conn::Sqlite(Lease::Transaction(p.begin().await?)),
            #[cfg(feature = "postgres")]
            Self::Postgres(p) => Conn::Postgres(Lease::Transaction(p.begin().await?)),
            #[cfg(feature = "mysql")]
            Self::MySql(p) => Conn::MySql(Lease::Transaction(p.begin().await?)),
        }))
    }
    pub(crate) async fn begin_write(&self) -> SqlResult<Tx> {
        #[cfg(feature = "sqlite")]
        #[allow(irrefutable_let_patterns)]
        if let Self::Sqlite(p) = self {
            return Ok(Tx(Conn::Sqlite(Lease::Transaction(
                p.begin_with("BEGIN IMMEDIATE").await?,
            ))));
        }
        self.begin().await
    }

    pub(crate) async fn close(&self) {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(p) => p.close().await,
            #[cfg(feature = "postgres")]
            Self::Postgres(p) => p.close().await,
            #[cfg(feature = "mysql")]
            Self::MySql(p) => p.close().await,
        }
    }

    /// Never lend a migration session (including advisory locks or altered
    /// session settings) to a request after a failed or cancelled command.
    pub(crate) async fn migrate(&self, m: &Migrations, command: &str) -> Result<String> {
        macro_rules! apply {
            ($p:expr,$apply:ident,$status:ident,$plan:ident,$check:ident,$revert:ident,$reverse:ident) => {{
                let mut c = $p.acquire().await?;
                if self.dialect() == Dialect::MySql || matches!(command, "apply" | "revert") {
                    // A cancelled SQLite rewrite may still have foreign keys
                    // disabled. MySQL's advisory lock lives for the session.
                    c.close_on_drop();
                }
                match command {
                    "apply" => Ok(format!("Applied {} migration(s).", m.$apply(&mut c).await?)),
                    "revert" => Ok(format!(
                        "Reverted {} migration(s).",
                        m.$revert(&mut c).await?
                    )),
                    "plan-reverse" => m.$reverse(&mut c).await,
                    "plan" => m.$plan(&mut c).await,
                    "status" => m.$status(&mut c).await,
                    "check" => m.$check(&mut c).await.map(|()| String::new()),
                    _ => Err(Error::Invalid("migration command")),
                }
            }};
        }
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(p) => apply!(p, apply, status, plan, check, revert, plan_reverse),
            #[cfg(feature = "postgres")]
            Self::Postgres(p) => apply!(
                p,
                apply_pg,
                status_pg,
                plan_pg,
                check_pg,
                revert_pg,
                plan_reverse_pg
            ),
            #[cfg(feature = "mysql")]
            Self::MySql(p) => apply!(
                p,
                apply_mysql,
                status_mysql,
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
        if let Self::Sqlite(p) = self {
            return p;
        }
        panic!("expected SQLite test pool")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_choice_never_downgrades_or_prints_credentials() {
        for raw in [
            "postgres://writer:demo@db.example/app?sslmode=disable",
            "postgresql://writer:demo@db.example/app?sslmode=verify-full&sslmode=prefer",
            "postgres://writer:demo@db.example/app?host=untrusted",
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
