use std::{
    any::TypeId,
    collections::{BTreeMap, HashSet},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::db::{Database, Open, Pool};
use crate::{
    Error, Result,
    auth::Accounts,
    data::{Field, Kind, Migrations, Model},
    web::{self, Catalog, Endpoint},
};
use axum::http::Uri;
use serde_json::Value;
#[cfg(feature = "images")]
use std::collections::HashMap;

mod access;
mod admission;
pub use admission::RequestSnapshot;
pub(crate) use admission::{
    Admission, AdmissionSettings, Admitted, RequestCounters, request_deadline,
};
mod assembly;
mod checks;
mod grants;
mod registration;
mod runtime;
pub use access::AccessPlan;
pub use checks::Check;
pub use grants::GrantRename;
pub use runtime::Application;
pub(crate) use runtime::{Runtime, shutdown};
#[cfg(feature = "sqlite")]
mod testing;
#[cfg(feature = "sqlite")]
pub use testing::TestApp;
const LOCAL_ORIGIN: &str = "http://127.0.0.1:8000";

/// Only the source basename and line belong in developer diagnostics.
/// Built-in routes have no application registration site.
#[derive(Clone, Copy, Default, Debug, serde::Serialize)]
pub(crate) struct Registration {
    file: &'static str,
    line: u32,
}

impl Registration {
    #[track_caller]
    pub(crate) fn caller() -> Self {
        let location = std::panic::Location::caller();
        Self {
            file: location
                .file()
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("source"),
            line: location.line(),
        }
    }

    pub(crate) fn explain(self, error: Error, kind: &str, name: &str) -> Error {
        match error {
            Error::Schema(reason) => Error::Schema(format!("{reason} ({kind} {name} at {self})")),
            other => other,
        }
    }
}

impl std::fmt::Display for Registration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            f.write_str("Nuages")
        } else {
            write!(f, "{}:{}", self.file, self.line)
        }
    }
}

struct ModelPlan {
    origin: Registration,
    rust_type: TypeId,
    rust_name: &'static str,
    projectable: &'static [&'static str],
    policy_site: Option<(TypeId, Registration)>,
    standalone_admin: Option<Registration>,
    protected: bool,
    staff_permissions: bool,
    explicit_model: Option<Registration>,
    link_endpoints: Option<[(&'static str, TypeId); 2]>,
    reports: std::collections::BTreeSet<&'static str>,
    fields: &'static [Field],
    account_reference: fn(&str) -> Option<TypeId>,
    register: fn(Migrations) -> Migrations,
    audit: bool,
}

struct MembershipPlan {
    root: TypeId,
    member: TypeId,
    account: TypeId,
    name: &'static str,
}

/// The registration used by a transaction. Direct data access and mounted
/// projections are intentionally distinct. Shared by all connections in one app.
#[derive(Default)]
pub(crate) struct ModelAccess {
    #[cfg(feature = "images")]
    pub command_image: Option<TypeId>,
    #[cfg(feature = "cache")]
    pub cache: crate::cache::Dependencies,
    pub session_keys: BTreeMap<&'static str, TypeId>,
    pub direct: HashSet<TypeId>,
    pub staff_grants: HashSet<(TypeId, TypeId)>,
    pub resources: BTreeMap<&'static str, Arc<dyn std::any::Any + Send + Sync>>,
}

#[derive(Default)]
pub(crate) struct Registry {
    #[cfg(feature = "i18n")]
    pub translations: crate::i18n::Inventory,
    pub profile: web::Profile,
    pub extensions: crate::commands::Extensions,
    pub origin: Registration,
    pub resource_origins: BTreeMap<&'static str, Registration>,
    models: BTreeMap<&'static str, ModelPlan>,
    memberships: Vec<MembershipPlan>,
    middleware: Vec<web::Middleware>,
    cors: web::Cors,
    pub catalog: Catalog,
    pub detail_templates: HashSet<&'static str>,
    pub(crate) staff_models: crate::resource::access::Models,
    pub(crate) sites: crate::resource::site::Sites,
    pub access: ModelAccess,
    pub endpoints: Vec<Endpoint>,
    pub home: Option<String>,
    pub requires_accounts: bool,
    account_model: Option<(&'static str, Registration)>,
    pub jobs: bool,
    pub tasks: crate::tasks::Registry,
    #[cfg(feature = "files")]
    pub files: crate::attachments::Config,
    pub commands: bool,
    // Only in effect during synchronous installation of an independent
    // resource tree. A later protected mount can always tighten access.
    pub independent: bool,
    pub resource_audit: bool,
    audit_scopes: bool,
    #[cfg(feature = "images")]
    pub image_options: HashMap<&'static str, crate::ImageOptions>,
}

/// Configuration is owned per application; no global model or route inventory.
pub struct App {
    #[cfg(feature = "i18n")]
    pub(crate) locales: Vec<crate::Locale>,
    #[cfg(feature = "cache")]
    pub(crate) cache: Option<crate::Cache>,
    title: String,
    data_migrations: Vec<crate::data::DataMigration>,
    accounts: Option<Accounts>,
    pub(crate) registry: Registry,
    pub(crate) failure: Option<Error>,
    diagnostics: Vec<Check>,
    resources: Vec<registration::Mount>,
    origin: Option<String>,
    templates: BTreeMap<String, String>,
    app_templates: Vec<(String, String, String)>,
    #[cfg(feature = "html")]
    template_filters: Vec<crate::ui::Filter>,
    assets: Vec<(String, String, &'static [u8])>,
    api_only: bool,
    body_limit: usize,
    read_timeout: Duration,
    admission: AdmissionSettings,
    shutdown_timeout: Option<Duration>,
    connections: u32,
    database: Database,
}

impl App {
    pub fn new(title: &str) -> Self {
        Self {
            #[cfg(feature = "cache")]
            cache: None,
            title: title.to_owned(),
            data_migrations: Vec::new(),
            accounts: None,
            #[cfg(feature = "i18n")]
            locales: Vec::new(),
            registry: Registry::default(),
            failure: None,
            diagnostics: Vec::new(),
            resources: Vec::new(),
            origin: None,
            templates: BTreeMap::new(),
            app_templates: Vec::new(),
            #[cfg(feature = "html")]
            template_filters: Vec::new(),
            assets: Vec::new(),
            api_only: false,
            body_limit: 2 * 1024 * 1024,
            read_timeout: Duration::from_secs(30),
            admission: AdmissionSettings::default(),
            shutdown_timeout: None,
            connections: 4,
            database: Database::default(),
        }
    }
    /// Register trusted, versioned maintenance code. Only explicit data
    /// migration files can invoke this handler, during apply or revert.
    pub fn data_migration(mut self, migration: crate::data::DataMigration) -> Self {
        self.data_migrations.push(migration);
        self
    }

    pub fn accounts(mut self, accounts: Accounts) -> Self {
        self.accounts = Some(accounts);
        self
    }
    /// Enable authenticated multi-model operations with audit and outbox.
    pub fn commands(mut self) -> Self {
        self.registry.commands = true;
        self.registry.jobs = true;
        self.registry.requires_accounts = true;
        self
    }
    /// Record the organization used by each audited operation. This adds
    /// a separate table, so run migrations make and apply when enabling it.
    /// Old events remain readable as [crate::AuditScope::Legacy].
    pub fn audit_scopes(mut self) -> Self {
        self.registry.audit_scopes = true;
        self
    }

    /// Store an optional image with a typed service record. Like a web
    /// cover it is linked atomically and requires explicit read authority.
    /// An owner must be deleted explicitly so its image can be retired.
    /// Use Restrict or a nullable SetNull reference on the owner itself.
    #[cfg(feature = "images")]
    #[track_caller]
    pub fn command_images<M: Model>(mut self, options: crate::ImageOptions) -> Self {
        if self
            .registry
            .access
            .command_image
            .replace(TypeId::of::<M>())
            .is_some()
        {
            self.reject(
                Error::Schema("only one command image owner may be declared".into()),
                Check::error(
                    "nuages.images.owner",
                    "Duplicate command image owner.",
                    "Register images on a single service model.",
                )
                .subject(M::NAME),
            );
        }
        if let Err(error) = options.validate() {
            self.reject(
                error,
                Check::error(
                    "nuages.images.options",
                    "Invalid image options.",
                    "Review the model's dimensions and upload limits.",
                )
                .subject(M::NAME),
            );
        }
        self.registry
            .image_options
            .insert(crate::service::SLOT, options);
        self.commands()
    }

    /// Configure storage for registered document slots. Image covers have
    /// their own storage and are unaffected by this setting.
    #[cfg(feature = "files")]
    #[track_caller]
    pub fn file_storage(mut self, storage: crate::FileStorage) -> Self {
        if let Err(error) = storage.validate() {
            self.reject(
                error,
                Check::error(
                    "nuages.storage.settings",
                    "Invalid storage settings.",
                    "Check storage paths and provider configuration.",
                ),
            );
        }
        self.registry.files.options = storage;
        self
    }

    /// Register a standalone form and its optional JSON endpoint.
    #[track_caller]
    pub fn form(self, view: crate::FormView) -> Self {
        self.register("form", view.name, |registry| view.bind(registry))
    }
    /// Apply a guard to all routes in registration order, independent of
    /// when the routes were added. Completed responses unwind in reverse.
    #[track_caller]
    pub fn middleware(mut self, layer: web::Middleware) -> Self {
        if self
            .registry
            .middleware
            .iter()
            .any(|other| layer.conflicts(other))
        {
            self.reject(
                Error::Schema("duplicate middleware data type; use distinct request types".into()),
                Check::error(
                    "nuages.middleware.duplicate",
                    "Duplicate middleware data type.",
                    "Use distinct request types for independent middleware.",
                ),
            );
        } else {
            self.registry.middleware.push(layer);
        }
        self
    }

    /// Allow a specific browser origin to access named API operations with
    /// credentials. Supply the exact origin and permitted request headers.
    /// Use the qualified route name for a generated resource. A short name
    /// is accepted only while unique. OpenAPI overrides do not grant CORS.
    /// Each operation grants its registered method (GET includes HEAD).
    /// Writes still require a session, Origin and a valid X-CSRF-Token.
    #[track_caller]
    pub fn cors(mut self, origin: &str, operations: &[&str], headers: &[&str]) -> Self {
        if let Err(e) = self.registry.cors.add(origin, operations, headers) {
            self.reject(
                e,
                Check::error(
                    "nuages.cors.grant",
                    "Invalid cross-origin grant.",
                    "Check the exact origin, request headers and unique route names.",
                ),
            );
        }
        self
    }

    #[track_caller]
    pub fn route(self, route: crate::Route) -> Self {
        let name = route.name.clone();
        self.register("route", &name, |registry| {
            route.bind(registry, std::convert::identity)
        })
    }
    /// Register optional GET and HEAD probes under a static path prefix.
    /// Liveness never uses the database. Readiness includes pool acquisition
    /// and a small database query, bounded by the configured timeout.
    #[track_caller]
    pub fn health_checks(self, base: &str, timeout: Duration) -> Self {
        self.register("health checks", base, |registry| {
            crate::operations::register(registry, base, timeout)
        })
    }
    pub fn api_only(mut self) -> Self {
        self.api_only = true;
        self
    }
    pub fn origin(mut self, origin: &str) -> Self {
        self.origin = Some(origin.trim_end_matches('/').to_owned());
        self
    }
    pub fn body_limit(mut self, bytes: usize) -> Self {
        self.body_limit = bytes;
        self
    }
    pub fn read_timeout(mut self, duration: Duration) -> Self {
        self.read_timeout = duration;
        self
    }
    /// One grace period starting at the shutdown signal for the HTTP server
    /// or dedicated worker. Defaults to waiting for completion. On expiry,
    /// return [Error::ShutdownTimeout] and reconcile outstanding work before
    /// retrying any external effect. This cannot preempt blocking user code.
    pub fn shutdown_timeout(mut self, duration: Duration) -> Self {
        self.shutdown_timeout = Some(duration);
        self
    }
    /// Select a driver from a checked server URL or explicit SQLite file.
    /// This value is scoped to this app and never saved in its migrations.
    #[track_caller]
    pub fn database_url(mut self, url: &str) -> Self {
        match Database::from_url(url) {
            Ok(db) => self.database = db,
            Err(e) => self.reject(e, Check::database_url()),
        }
        self
    }
    pub fn database(mut self, database: Database) -> Self {
        self.database = database;
        self
    }
    pub fn connections(mut self, count: u32) -> Self {
        self.connections = count;
        self
    }
    /// Install a project override or a standalone template. An override
    /// wins over the same qualified name registered through template_in.
    pub fn template(mut self, name: &str, source: &str) -> Self {
        self.templates.insert(name.to_owned(), source.to_owned());
        self
    }
    /// Register a reusable app's template under namespace/name. Use
    /// "./card.html" from a sibling template, or a fully qualified name
    /// from any template. Framework originals live under "nuages/".
    pub fn template_in(mut self, namespace: &str, name: &str, source: &str) -> Self {
        self.app_templates
            .push((namespace.into(), name.into(), source.into()));
        self
    }
    /// Register a synchronous, fallible transformation for one template value.
    /// Use a distinct identifier per app or module. Filters should be pure:
    /// render time is not a place for I/O, mutations or permission checks.
    /// Results are ordinary escaped data. API-only projects skip registration.
    #[track_caller]
    pub fn template_filter<I, O>(
        self,
        name: &str,
        filter: impl Fn(I) -> Result<O> + Send + Sync + 'static,
    ) -> Self
    where
        I: serde::de::DeserializeOwned,
        O: serde::Serialize,
    {
        #[cfg(feature = "html")]
        {
            let mut app = self;
            app.template_filters
                .push(crate::ui::Filter::new(name, Registration::caller(), filter));
            app
        }
        #[cfg(not(feature = "html"))]
        {
            let _ = (name, filter);
            self
        }
    }
    /// Register public bytes under namespace/name. Only HTML sites publish
    /// assets. Never pass private files, upload paths or credentials here.
    pub fn asset(mut self, namespace: &str, name: &str, bytes: &'static [u8]) -> Self {
        self.assets.push((namespace.into(), name.into(), bytes));
        self
    }
    pub(crate) fn listener_origin(mut self, addr: SocketAddr) -> Self {
        self.origin.get_or_insert_with(|| format!("http://{addr}"));
        self
    }
    pub(crate) fn for_cli(mut self, dir: PathBuf) -> Self {
        self.accounts = self.accounts.map(|a| a.for_cli(dir));
        self
    }

    pub fn run(self) -> Result<()> {
        crate::commands::run(self)
    }
}

pub(crate) struct Definition {
    pub profile: web::Profile,
    pub(crate) staff_models: crate::resource::access::Models,
    pub(crate) admin_homes: crate::resource::site::HomeLinks,
    #[cfg(feature = "i18n")]
    pub locales: crate::i18n::Catalog,
    pub title: String,
    #[cfg(feature = "cache")]
    pub cache: Option<crate::Cache>,
    pub middleware: Vec<web::Middleware>,
    pub cors: web::Cors,
    pub storage: Arc<ModelAccess>,
    pub commands: bool,
    audit_scopes: bool,
    audit: bool,
    pub catalog: Catalog,
    pub home: Option<String>,
    pub body_limit: usize,
    pub read_timeout: Duration,
    admission: AdmissionSettings,
    shutdown_timeout: Option<Duration>,
    pub origin: String,
    pub host: String,
    pub secure: bool,
    pub openapi: axum::body::Bytes,
    api: Value,
    jobs: bool,
    pub tasks: crate::tasks::Registry,
    #[cfg(feature = "html")]
    renderer: Option<crate::ui::Renderer>,
    #[cfg(feature = "html")]
    assets: crate::assets::Assets,
}

impl Definition {
    pub(crate) fn asset_url(&self, name: &str) -> Result<String> {
        #[cfg(feature = "html")]
        {
            self.assets.url(name)
        }
        #[cfg(not(feature = "html"))]
        {
            let _ = name;
            Err(Error::NotFound)
        }
    }
}

pub struct Project {
    diagnostics: Vec<Check>,
    #[cfg(feature = "i18n")]
    translations: crate::i18n::Inventory,
    root: PathBuf,
    models: BTreeMap<&'static str, ModelPlan>,
    accounts: Option<Accounts>,
    migrations: Migrations,
    routes: Vec<Endpoint>,
    connections: u32,
    database: Database,
    definition: Arc<Definition>,
    #[cfg(feature = "images")]
    image_options: HashMap<&'static str, crate::ImageOptions>,
    #[cfg(feature = "files")]
    files: crate::attachments::Config,
}

fn private_dir(path: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(path)?;
    if !std::fs::symlink_metadata(path)?.is_dir() {
        return Err(Error::Schema(
            "local data must reside in a real directory".into(),
        ));
    }
    Ok(())
}

impl Project {
    /// Resolve declared resource and form fields and keys registered by any
    /// application locale. No database reads, template execution or dynamic
    /// choices are needed. A missing catalog entry leaves plain text and
    /// built-in defaults available. This does not parse Rust or HTML source.
    #[cfg(feature = "i18n")]
    pub fn translation_report(&self, tag: &str) -> Result<Vec<crate::TranslationStatus>> {
        self.translations.report(&self.definition.locales, tag)
    }

    /// Look up an asset without starting a server or opening a database.
    pub fn asset_url(&self, name: &str) -> Result<String> {
        self.definition.asset_url(name)
    }

    /// Publish registered bytes below a new directory in the project root.
    /// Mount that directory at /static/. No database or application server
    /// is started. Requires atomic no-replace rename on Linux or macOS.
    pub fn collect_static(&self, directory: &str) -> Result<usize> {
        #[cfg(feature = "html")]
        {
            self.definition.assets.collect(&self.root, directory)
        }
        #[cfg(not(feature = "html"))]
        {
            let _ = directory;
            Err(Error::Invalid("collectstatic requires the html feature"))
        }
    }

    /// Check declarations only. Use [Migrations::check_history] to also
    /// compare storage declarations with the migration files on disk.
    pub fn check(&self) -> Result<()> {
        self.migrations.validate_for(self.database.dialect())
    }

    pub fn describe(&self) -> Value {
        self.definition.api.clone()
    }
    pub fn migrations(&self) -> &Migrations {
        &self.migrations
    }

    /// Compile a checked local history for the configured engine and review
    /// the changes after `from`. Never connects, runs data handlers or checks
    /// installed state. Compare the prefix with migration status before use.
    pub fn rollout_impact(
        &self,
        from: impl Into<crate::data::MigrationPoint>,
    ) -> Result<crate::data::Rollout> {
        self.database.validate()?;
        self.migrations
            .rollout_for(from.into(), Some(self.database_dialect()))
    }

    pub(crate) fn backfill_model(&self, name: &str) -> Result<(TypeId, bool, &'static [Field])> {
        let model = self
            .models
            .get(name)
            .ok_or_else(|| Error::Schema(format!("unregistered backfill model {name}")))?;
        Ok((
            model.rust_type,
            !self.definition.storage.direct.contains(&model.rust_type),
            model.fields,
        ))
    }

    pub(crate) fn backfill_state(&self) -> Result<(PathBuf, String)> {
        let target = self.database.backfill_target(&self.root)?;
        let local = self.root.join(".local");
        private_dir(&local)?;
        let directory = local.join("backfills");
        private_dir(&directory)?;
        Ok((directory, target))
    }

    pub(crate) async fn backfill_pool(&self) -> Result<Pool> {
        self.connect(Open::Start).await
    }

    pub(crate) fn database_dialect(&self) -> crate::db::Dialect {
        self.database.dialect()
    }

    pub(crate) async fn catalog_pool(&self) -> Result<Pool> {
        self.connect(Open::Catalog).await
    }

    /// Check an existing, unjournaled database against one initial schema
    /// migration without changing it. SQLite uses its exact stored DDL.
    /// PostgreSQL and MySQL need a separate, trusted installation of that
    /// same migration on the same engine. No reference rows are copied.
    pub async fn preview_baseline(&self, reference: Option<&Database>) -> Result<String> {
        self.migrations
            .adopt(&self.root, &self.database, reference, false)
            .await
    }

    /// Recheck the existing tables and register migration 1 without running
    /// their DDL or changing existing keys. Back up and stop other writers
    /// until verification completes. An existing history is never replaced.
    pub async fn baseline(&self, reference: Option<&Database>) -> Result<String> {
        self.migrations
            .adopt(&self.root, &self.database, reference, true)
            .await
    }

    /// SQLite's file location, or None for a server database.
    pub fn database_path(&self) -> Option<PathBuf> {
        self.database.sqlite_path(&self.root).ok()
    }

    /// Print a reviewable Rust declaration without creating a route, writing
    /// source files, or granting access. A model with no web selection needs
    /// an explicit field list on the derive before it can use schema!().
    pub fn schema(&self, name: &str) -> Result<String> {
        let mut matching = self
            .models
            .iter()
            .filter(|(n, _)| **n == name || n.rsplit('.').next() == Some(name));
        let Some((label, info)) = matching.next() else {
            return Err(Error::NotFound);
        };
        if matching.next().is_some() {
            return Err(Error::MultipleObjects);
        }
        let declared = info
            .fields
            .iter()
            .any(|f| f.readable || f.create || f.update);
        let fields: Vec<_> = info
            .fields
            .iter()
            .filter(|f| {
                if !info.projectable.contains(&f.column) || f.kind.is_ref() || f.from_actor {
                    return false;
                }
                if declared {
                    return f.readable;
                }
                // Suggestions for an unreviewed model are conservative. Names
                // are only a drafting aid. Mark confidential fields private.
                let normalized = f.name.to_ascii_lowercase().replace('_', "");
                !matches!(f.kind, Kind::Document)
                    && ![
                        "password",
                        "passwd",
                        "passphrase",
                        "token",
                        "secret",
                        "credential",
                        "apikey",
                        "privatekey",
                        "salt",
                        "hash",
                    ]
                    .iter()
                    .any(|part| normalized.contains(part))
            })
            .collect();
        if !fields.iter().any(|f| f.name == "id") {
            return Err(Error::Schema(format!(
                "{label} needs a readable id before a schema can be drafted"
            )));
        }
        if !declared {
            let selected = fields
                .iter()
                .map(|f| {
                    if f.kind.is_key() || f.kind == Kind::Revision {
                        f.name.to_owned()
                    } else {
                        format!("{}(read_only)", f.name)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            return Ok(format!("#[schema(fields({selected}))]"));
        }
        let ty = info.rust_name;
        let fields = fields.iter().map(|f| f.name).collect::<Vec<_>>().join(", ");
        Ok(format!(
            "schema!({ty}View for {ty}, fields({fields}), read_only);"
        ))
    }

    async fn connect(&self, mode: Open) -> Result<Pool> {
        if matches!(mode, Open::Apply) && self.database.is_local_default() {
            private_dir(&self.root.join(".local"))?;
        }
        self.database
            .connect(&self.root, self.connections, mode)
            .await
    }

    async fn account_identities(&self, pool: &Pool, apply: bool) -> Result<()> {
        if let Some(accounts) = &self.accounts {
            accounts
                .reconcile_identity(pool, apply, self.definition.audit)
                .await?;
        }
        Ok(())
    }

    /// Inspect the configured database with the normal migration journal
    /// and catalog checks. Does not apply, undo or resume any work.
    pub async fn migration_status(&self) -> Result<crate::data::MigrationStatus> {
        let pool = self.connect(Open::Inspect).await?;
        let result = async {
            let mut report = pool.migration_status(&self.migrations).await?;
            if let Some(accounts) = &self.accounts
                && accounts.identity_plan().is_some()
            {
                report.identity = Some(accounts.identity_status(&pool).await?);
            }
            Ok(report)
        }
        .await;
        pool.close().await;
        result
    }

    pub async fn migration_command(&self, name: &str) -> Result<String> {
        if name == "check" {
            self.migrations.check_history()?;
            return Ok(
                "Storage declarations match migration files. Database not inspected.".into(),
            );
        }
        if name == "make" {
            return Ok(self
                .migrations
                .make()?
                .map(|p| {
                    p.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
                .unwrap_or_else(|| "No changes.".into()));
        }
        if name == "status" {
            return Ok(self.migration_status().await?.to_string());
        }
        if !matches!(name, "plan" | "plan-reverse" | "apply" | "revert") {
            return Err(Error::Invalid("migration command"));
        }
        self.run_migrations(name, &self.migrations).await
    }

    /// Preview or apply a reviewed empty-install squash and its remaining
    /// migrations. This rejects databases using the original history.
    /// Ordinary commands automatically recognize an installed squash.
    pub async fn migration_squashed(&self, name: &str) -> Result<String> {
        if !matches!(name, "plan" | "apply") {
            return Err(Error::Invalid("squashed migration command"));
        }
        self.run_migrations(name, &self.migrations.squashed()).await
    }

    /// Run or preview only the range up to a numbered migration, retaining
    /// all files for history validation. Use "apply"/"plan" to move forward,
    /// "revert"/"plan-reverse" to move backward. Never infer a downgrade.
    /// Reverting to N keeps N installed. Earlier schemas require their own
    /// compatible app version before accepting requests.
    pub async fn migration_to(&self, name: &str, target: usize) -> Result<String> {
        if !matches!(name, "apply" | "plan" | "revert" | "plan-reverse") {
            return Err(Error::Invalid("migration target command"));
        }
        let migrations = self.migrations.through(target)?;
        self.run_migrations(name, &migrations).await
    }

    /// Apply an app node with its missing prerequisites, or unapply it and
    /// its installed dependents. The reverse target is inclusive. Reversible
    /// operations append checked inverse events, preserving unrelated work.
    pub async fn migration_app(&self, command: &str, app: &str, name: &str) -> Result<String> {
        let undo = match command {
            "apply" | "plan" => false,
            "revert" | "plan-reverse" => true,
            _ => return Err(Error::Invalid("app migration command")),
        };
        let migrations = self.migrations.named_target(app, name, undo)?;
        self.run_migrations(command, &migrations).await
    }

    async fn run_migrations(&self, name: &str, migrations: &Migrations) -> Result<String> {
        let mode = if name == "apply" {
            Open::Apply
        } else {
            Open::Inspect
        };
        let pool = self.connect(mode).await?;
        let result = async {
            #[cfg(feature = "mfa")]
            if name == "apply"
                && let Some(accounts) = &self.accounts
            {
                accounts.check_staff_transition(&pool).await?;
            }
            let (mut result, complete) = pool.migrate_with_tip(migrations, name).await?;
            // The driver has verified the actual journal and released its
            // migration lock. Identity reconciliation owns a separate unit.
            if complete
                && let Some(accounts) = &self.accounts
                && let Some(plan) = accounts.identity_plan()
            {
                match name {
                    "apply" => self.account_identities(&pool, true).await?,
                    "plan" => result.push_str(&format!("\n-- {plan}\n")),
                    _ => {}
                }
            }
            Ok(result)
        }
        .await;
        pool.close().await;
        result
    }
}
