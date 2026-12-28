use std::{
    any::TypeId,
    collections::{BTreeMap, HashMap, HashSet},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::db::{Database, Open, Pool};
use crate::{
    Error, Result,
    auth::{Accounts, Auth},
    client::Client,
    data::{Field, Key, Kind, Migrations, Model, ObjectId, RecordKey},
    effects::{self, Jobs},
    resource::{Policy, Resource},
    spec,
    web::{self, BodyKind, Catalog, Endpoint, Format, Response},
};
use axum::{
    Router,
    http::{Method, Uri},
};
use serde_json::Value;

mod access;
pub use access::AccessPlan;
mod checks;
pub use checks::Check;
mod grants;
pub use grants::GrantRename;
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
    fn caller() -> Self {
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
    policy_site: Option<TypeId>,
    staff_permissions: bool,
    explicit_model: bool,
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
    audit_scopes: bool,
    #[cfg(feature = "images")]
    pub image_options: HashMap<&'static str, crate::ImageOptions>,
}

impl Registry {
    pub(crate) fn membership<Root: Model, Member: Model, Account: crate::data::Entity>(
        &mut self,
    ) -> Result<()> {
        self.requires_accounts = true;
        self.model::<Root>()?;
        self.model::<Member>()?;
        self.memberships.push(MembershipPlan {
            root: TypeId::of::<Root>(),
            member: TypeId::of::<Member>(),
            account: TypeId::of::<Account>(),
            name: Member::NAME,
        });
        Ok(())
    }
    pub(crate) fn require_audit_scopes(&mut self) {
        self.audit_scopes = true;
    }

    pub(crate) fn mount<M: Policy<Site>, Site: 'static>(&mut self) -> Result<()> {
        self.model::<M>()?;
        let model = self.models.get_mut(M::NAME).ok_or(Error::Internal)?;
        let site = TypeId::of::<Site>();
        if model.policy_site.is_some_and(|active| active != site) {
            return Err(Error::Schema(format!(
                "{} cannot use different policy sites within one application",
                M::NAME
            )));
        }
        model.policy_site = Some(site);
        model.staff_permissions = M::STAFF_PERMISSIONS;
        model.audit |= M::STAFF_PERMISSIONS;
        Ok(())
    }
    pub(crate) fn model<M: Model>(&mut self) -> Result<()> {
        if let Some(old) = self.models.get(M::NAME) {
            if old.rust_type != TypeId::of::<M>() {
                return Err(Error::Schema(format!(
                    "duplicate model {} first registered at {}",
                    M::NAME,
                    old.origin
                )));
            }
            return Ok(());
        }
        self.models.insert(
            M::NAME,
            ModelPlan {
                origin: self.origin,
                rust_type: TypeId::of::<M>(),
                rust_name: M::RUST_NAME,
                projectable: M::COLUMNS,
                policy_site: None,
                staff_permissions: false,
                explicit_model: false,
                reports: Default::default(),
                fields: M::FIELDS,
                account_reference: M::account_reference,
                register: Migrations::model::<M>,
                audit: M::AUDIT_REQUIRED,
            },
        );
        Ok(())
    }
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
    origin: Option<String>,
    templates: BTreeMap<String, String>,
    app_templates: Vec<(String, String, String)>,
    #[cfg(feature = "html")]
    template_filters: Vec<crate::ui::Filter>,
    assets: Vec<(String, String, &'static [u8])>,
    api_only: bool,
    body_limit: usize,
    read_timeout: Duration,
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
            origin: None,
            templates: BTreeMap::new(),
            app_templates: Vec::new(),
            #[cfg(feature = "html")]
            template_filters: Vec::new(),
            assets: Vec::new(),
            api_only: false,
            body_limit: 2 * 1024 * 1024,
            read_timeout: Duration::from_secs(30),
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

    #[track_caller]
    fn register(
        mut self,
        kind: &str,
        name: &str,
        bind: impl FnOnce(&mut Registry) -> Result<()>,
    ) -> Self {
        let origin = Registration::caller();
        let start = self.registry.endpoints.len();
        self.registry.origin = origin;
        let result = bind(&mut self.registry);
        self.registry.origin = Registration::default();
        match result {
            Ok(()) => {
                // An app mount may create multiple routes, including inline
                // children. Keep the site with the endpoint through api_only.
                for endpoint in &mut self.registry.endpoints[start..] {
                    endpoint.origin = origin;
                }
            }
            Err(err) => {
                self.registry.endpoints.truncate(start);
                self.reject(
                    origin.explain(err, kind, name),
                    Check::declaration(kind, name),
                );
            }
        }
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
    #[track_caller]
    pub fn model<M: Model>(self) -> Self {
        self.register("model", M::NAME, |registry| {
            registry.model::<M>()?;
            if let Some(model) = registry.models.get_mut(M::NAME) {
                model.explicit_model = true;
            }
            Ok(())
        })
    }
    #[track_caller]
    pub fn mount<M: Policy<Site>, Site: 'static>(self, resource: Resource<M, Site>) -> Self {
        self.register("model", M::NAME, |registry| {
            let previous = registry.requires_accounts;
            resource.install(registry)?;
            if !previous && registry.requires_accounts {
                registry.account_model = Some((M::NAME, registry.origin));
            }
            Ok(())
        })
    }
    pub(crate) fn listener_origin(mut self, addr: SocketAddr) -> Self {
        self.origin.get_or_insert_with(|| format!("http://{addr}"));
        self
    }
    pub(crate) fn for_cli(mut self, dir: PathBuf) -> Self {
        self.accounts = self.accounts.map(|a| a.for_cli(dir));
        self
    }

    /// Create the application definition without touching the database.
    pub fn project(self, root: impl Into<PathBuf>) -> Result<Project> {
        self.assemble(root.into(), &mut Vec::new())
    }

    fn assemble(mut self, root: PathBuf, issues: &mut Vec<Check>) -> Result<Project> {
        let settings = self.check_settings(issues);
        let origin = match self.failure.take().map_or(settings, Err) {
            Ok(origin) => origin,
            Err(err) => {
                // Independent paths can still be checked without resolving
                // dependent templates, models or a partially installed app.
                if self.api_only {
                    self.registry.endpoints.retain(|e| e.format != Format::Html);
                }
                let _ = self
                    .registry
                    .catalog
                    .index(&mut self.registry.endpoints, issues);
                return Err(err);
            }
        };
        let public_origin = self.origin.unwrap_or_else(|| LOCAL_ORIGIN.to_owned());
        let authority = origin.authority().ok_or(Error::Invalid("origin"))?;
        let secure = origin.scheme_str() == Some("https");
        let mut reg = self.registry;
        #[cfg(feature = "cache")]
        reg.access.cache.validate(self.cache.is_some(), |id| {
            reg.models.values().any(|model| model.rust_type == id)
        })?;
        let admin_homes = if self.api_only {
            Default::default()
        } else {
            std::mem::take(&mut reg.sites).install(&mut reg.endpoints)?
        };
        if self.api_only {
            reg.endpoints.retain(|e| e.format != Format::Html);
            reg.home = None;
        }
        let mut dependency = None;
        for ep in reg
            .endpoints
            .iter()
            .filter(|ep| !reg.commands && ep.webhook().is_some())
        {
            issues.push(
                Check::error(
                    "nuages.route.webhook",
                    "Webhook commands are disabled.",
                    "Enable App::commands on this application.",
                )
                .subject(&ep.name)
                .at(ep.origin),
            );
            dependency.get_or_insert(ep.origin.explain(
                Error::Schema("enable App::commands to receive webhooks".into()),
                "route",
                &ep.name,
            ));
        }
        if self.accounts.is_none() {
            let missing = || Error::Schema("this resource requires accounts".into());
            let account = || {
                Check::error(
                    "nuages.accounts.required",
                    "This registration requires accounts.",
                    "Configure App::accounts or remove the protected registration.",
                )
            };
            if let Some((model, origin)) = reg.account_model {
                issues.push(account().subject(model).at(origin));
                dependency.get_or_insert(origin.explain(missing(), "model", model));
            }
            for ep in reg
                .endpoints
                .iter()
                .filter(|ep| ep.service().is_some_and(|s| !s.public))
            {
                issues.push(account().subject(&ep.name).at(ep.origin));
                dependency.get_or_insert(ep.origin.explain(missing(), "route", &ep.name));
            }
            if reg.requires_accounts && dependency.is_none() {
                issues.push(account());
                dependency = Some(missing());
            }
        }
        if let Some(error) = dependency {
            let _ = reg.catalog.index(&mut reg.endpoints, issues);
            return Err(error);
        }
        if let Some(base) = admin_homes.get(&None)
            && !reg.staff_models.is_empty()
        {
            crate::resource::access::install(&mut reg.endpoints, base);
        }
        let html = reg.endpoints.iter().any(|r| r.format == Format::Html);
        if html && !cfg!(feature = "html") {
            return Err(Error::Schema(
                "enable the html feature or select api_only".into(),
            ));
        }
        #[cfg(feature = "html")]
        let assets = if html {
            crate::assets::Assets::new(self.assets)?
        } else {
            Default::default()
        };
        #[cfg(feature = "i18n")]
        let locales = crate::i18n::Catalog::build(self.locales)?;
        #[cfg(feature = "html")]
        let renderer = if html {
            let templates =
                crate::ui::Renderer::for_site(self.templates, self.app_templates, assets.clone())?;
            #[cfg(feature = "i18n")]
            let templates = templates.localized(locales.clone());
            let templates = templates.with_filters(self.template_filters, issues)?;
            #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
            if let Some(form) = self.accounts.as_ref().and_then(Accounts::social_form) {
                reg.detail_templates.extend(form.templates());
            }
            if let Some(form) = self.accounts.as_ref().and_then(Accounts::profile_form) {
                reg.detail_templates.extend(form.templates());
            }
            for name in &reg.detail_templates {
                templates.check(name)?;
            }
            Some(templates)
        } else {
            None
        };

        let mut migrations = Migrations::new(root.join("migrations"));
        for program in self.data_migrations {
            migrations = migrations.data_migration(program);
        }
        reg.resolve_storage(issues)?;
        let storage = &reg.access.direct;
        self.accounts = self.accounts.map(|a| a.for_web(html, &public_origin));
        if let Some(accounts) = &mut self.accounts {
            accounts.validate()?;
            accounts.check_profile_resource(&reg.access)?;
            for plan in &reg.memberships {
                if !storage.contains(&plan.root)
                    || !storage.contains(&plan.member)
                    || accounts.account_type() != plan.account
                {
                    return Err(Error::Schema(format!(
                        "{} requires a storage-only organization and membership using the configured account type",
                        plan.name
                    )));
                }
            }
            accounts.bind_tokens(&public_origin, &reg.endpoints)?;
            for m in reg.models.values() {
                if accounts.uses_uuid()
                    && m.fields
                        .iter()
                        .any(|f| f.target == Some(accounts.principal_table()))
                {
                    return Err(Error::Schema(format!(
                        "{} must use UUID references to the public account table",
                        m.rust_name
                    )));
                }
                for f in m
                    .fields
                    .iter()
                    .filter(|f| f.from_actor || !f.related.is_empty())
                {
                    if !f.kind.is_ref()
                        || f.target != Some(accounts.user_table())
                        || (m.account_reference)(f.name)
                            != Some(accounts.reference_type(f.nullable))
                    {
                        return Err(Error::Schema(format!(
                            "{}.{} must refer to the configured Rust account type",
                            m.rust_name, f.name
                        )));
                    }
                }
            }
            migrations = migrations.module("accounts", accounts.schema()?);
            if !reg.access.session_keys.is_empty() {
                migrations = migrations.module("session_values", crate::auth::SESSION_VALUE_SCHEMA);
            }
            #[cfg(feature = "mfa")]
            if accounts.staff_mfa_enabled() {
                migrations = migrations.module("staff_mfa", crate::auth::STAFF_MFA_SCHEMA);
            }
            if let Some(schema) = accounts.identity_schema()? {
                migrations = migrations.module("uuid_identity", schema);
            }
            if accounts.api_tokens_enabled() {
                migrations = migrations.module("api_tokens", crate::auth::TOKEN_SCHEMA);
            }
            if accounts.email_login() {
                migrations = migrations.module("email_login", crate::auth::EMAIL_SCHEMA);
            }
            #[cfg(feature = "github")]
            if accounts.github_enabled() {
                migrations = migrations.module("github_login", crate::auth::github::SCHEMA);
            }
            #[cfg(any(feature = "google", feature = "microsoft"))]
            if accounts.oidc_enabled() {
                migrations = migrations.module("oidc_login", crate::auth::social::OIDC_SCHEMA);
            }
            #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
            if accounts.social_providers().next().is_some() {
                migrations = migrations
                    .module("social_access", crate::auth::social::ACCESS_SCHEMA)
                    .module(
                        "social_recovery_site",
                        crate::auth::social::RECOVERY_SITE_SCHEMA,
                    );
            }
            web::register_accounts(&mut reg.endpoints, accounts, html);
        }
        #[cfg(feature = "images")]
        if reg
            .access
            .command_image
            .is_some_and(|ty| !storage.contains(&ty))
        {
            return Err(Error::Schema(
                "command image owner must be a registered storage model".into(),
            ));
        }
        #[cfg(feature = "images")]
        if reg.access.command_image.is_none()
            && reg
                .endpoints
                .iter()
                .any(|ep| ep.body == BodyKind::CommandImage)
        {
            return Err(Error::Schema(
                "register an image owner for multipart service views".into(),
            ));
        }
        // Only apps using a UUID and an effect ledger need the mapping.
        // Model primary and foreign keys always store the UUID itself.
        let audit = reg.commands || reg.audit_scopes || reg.models.values().any(|m| m.audit);
        #[cfg(feature = "images")]
        let attachments = !reg.image_options.is_empty();
        #[cfg(not(feature = "images"))]
        let attachments = false;
        if (audit || reg.jobs || attachments)
            && reg
                .models
                .values()
                .any(|m| m.fields.iter().any(|f| f.kind == Kind::UuidKey))
        {
            migrations = migrations.module("uuid_target", effects::UUID_SCHEMA);
        }
        if audit {
            migrations = migrations.module("audit", effects::AUDIT_SCHEMA);
        }
        if reg.audit_scopes {
            migrations = migrations.module("audit_scope", effects::scope::SCHEMA);
        }
        #[cfg(feature = "cache")]
        if self.cache.is_some() {
            migrations = migrations.module("cache_generation", crate::cache::SCHEMA);
        }
        if reg.jobs {
            migrations = migrations.module("outbox", effects::JOB_SCHEMA);
        }
        reg.tasks.validate()?;
        if reg.tasks.enabled() {
            migrations = migrations.task_queue();
        }
        #[cfg(feature = "images")]
        if !reg.image_options.is_empty() {
            migrations = migrations.module("media", crate::media::SCHEMA);
        }
        #[cfg(feature = "files")]
        if reg.files.enabled() {
            migrations = migrations.module("attachments", crate::attachments::SCHEMA);
        }
        for info in reg.models.values() {
            migrations = (info.register)(migrations)
        }
        #[cfg(feature = "html")]
        assets.install(&mut reg.endpoints);
        if let Some(ref home) = reg.home
            && home != "/"
            && !reg.endpoints.iter().any(|e| e.path == "/")
        {
            reg.endpoints.push(Endpoint::new(
                "home",
                Method::GET,
                "/",
                Format::Static,
                BodyKind::Empty,
                None,
                |ctx| async move {
                    Response::redirect(ctx.state.home.as_deref().ok_or(Error::NotFound)?)
                },
            ));
        }
        reg.endpoints.push(Endpoint::new(
            "openapi",
            Method::GET,
            "/openapi.json",
            Format::Static,
            BodyKind::Empty,
            None,
            |ctx| async move {
                Ok(Response::bytes(
                    ctx.state.openapi.clone(),
                    "application/json",
                ))
            },
        ));
        reg.catalog.languages = vec!["ko", "en"];
        #[cfg(feature = "i18n")]
        reg.catalog.languages.extend(
            locales
                .labels()
                .map(|(tag, _)| tag)
                .filter(|t| !matches!(*t, "ko" | "en")),
        );
        reg.catalog.index(&mut reg.endpoints, issues)?;
        if !self.api_only {
            reg.profile.resolve(&reg.catalog, &reg.endpoints)?;
        }
        reg.cors.resolve(&reg.catalog, &reg.endpoints).inspect_err(|_| {
            issues.push(Check::error(
                "nuages.cors.operation",
                "Invalid cross-origin route configuration.",
                "Use qualified API route names and one grant per origin with the required request headers.",
            ));
        })?;
        let api = spec::document(
            &self.title,
            secure,
            self.accounts.as_ref(),
            &reg.endpoints,
            &reg.catalog.languages,
        )?;
        let project = Project {
            #[cfg(feature = "i18n")]
            translations: reg.translations,
            root,
            migrations,
            models: reg.models,
            accounts: self.accounts,
            routes: reg.endpoints,
            connections: self.connections,
            database: self.database,
            #[cfg(feature = "images")]
            image_options: reg.image_options,
            #[cfg(feature = "files")]
            files: reg.files,
            definition: Definition {
                profile: reg.profile,
                #[cfg(feature = "i18n")]
                locales,
                #[cfg(feature = "cache")]
                cache: self.cache,
                title: self.title,
                middleware: reg.middleware,
                cors: reg.cors,
                staff_models: reg.staff_models,
                admin_homes,
                home: reg.home,
                catalog: reg.catalog,
                storage: Arc::new(reg.access),
                body_limit: self.body_limit,
                read_timeout: self.read_timeout,
                shutdown_timeout: self.shutdown_timeout,
                origin: public_origin,
                host: authority.as_str().to_owned(),
                secure,
                openapi: serde_json::to_vec(&api)?.into(),
                api,
                jobs: reg.jobs,
                tasks: reg.tasks,
                commands: reg.commands,
                audit_scopes: reg.audit_scopes,
                #[cfg(feature = "html")]
                renderer,
                #[cfg(feature = "html")]
                assets,
            }
            .into(),
        };
        project.check()?;
        Ok(project)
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
    pub catalog: Catalog,
    pub home: Option<String>,
    pub body_limit: usize,
    pub read_timeout: Duration,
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
        self.migrations.validate()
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
            let audit = self.definition.commands
                || self.definition.audit_scopes
                || self.models.values().any(|m| m.audit);
            accounts.reconcile_identity(pool, apply, audit).await?;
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

    pub async fn start(&self) -> Result<Application> {
        self.start_checked(&self.migrations).await
    }

    /// Run a previous model revision after optional scalar columns were added.
    /// Supply the complete newer history, the reviewed source point and the
    /// exact target checksum from [Migrations::rollout_from]. The installed
    /// database must match the new tip. Automatic workers remain stopped.
    /// HTTP writes can still run, so review business compatibility separately.
    pub async fn start_during_expansion(
        &self,
        from: impl Into<crate::data::MigrationPoint>,
        through_checksum: &str,
    ) -> Result<Application> {
        let expanded = self.migrations.expanded(from.into(), through_checksum)?;
        Ok(self.start_checked(&expanded).await?.without_workers())
    }

    async fn start_checked(&self, migrations: &Migrations) -> Result<Application> {
        let pool = self.connect(Open::Start).await?;
        if let Err(e) = pool.migrate(migrations, "check").await {
            pool.close().await;
            return Err(e);
        }
        if let Err(error) = self.account_identities(&pool, false).await {
            pool.close().await;
            return Err(error);
        }
        if self.accounts.is_some() || cfg!(feature = "images") {
            private_dir(&self.root.join(".local"))?;
        }
        let auth = self
            .accounts
            .clone()
            .map(|a| {
                Auth::new(pool.clone(), a).map(|auth| auth.with_resources(&self.definition.storage))
            })
            .transpose()?;
        #[cfg(feature = "images")]
        let media = {
            let mut media = HashMap::new();
            for (&name, options) in &self.image_options {
                media.insert(
                    name,
                    crate::media::Media::new(
                        pool.clone(),
                        self.root.join(".local/media"),
                        options.clone(),
                    )?,
                );
            }
            media
        };
        #[cfg(feature = "files")]
        let files = self
            .files
            .open(&self.root.join(".local/files"), pool.clone())?;
        #[cfg(feature = "files")]
        if let Some(files) = &files {
            files.check_namespace().await?;
        }
        let state = Arc::new(Runtime {
            abort_http: self
                .definition
                .shutdown_timeout
                .map(|_| tokio::sync::watch::channel(false).0),
            metrics: pool.metrics().clone(),
            definition: self.definition.clone(),
            pool,
            auth,
            receipts: Default::default(),
            #[cfg(feature = "images")]
            media,
            #[cfg(feature = "files")]
            files,
        });
        let router = web::router(state.clone(), &self.routes)?;
        Ok(Application {
            state,
            router,
            http_workers: true,
        })
    }
}

pub(crate) struct Runtime {
    pub abort_http: Option<tokio::sync::watch::Sender<bool>>,
    pub metrics: crate::Metrics,
    receipts: std::sync::Mutex<HashMap<ReceiptKey, Receipt>>,
    definition: Arc<Definition>,
    pub pool: Pool,
    pub auth: Option<Auth>,
    #[cfg(feature = "images")]
    pub media: HashMap<&'static str, crate::media::Media>,
    #[cfg(feature = "files")]
    pub files: Option<crate::attachments::Files>,
}
impl std::ops::Deref for Runtime {
    type Target = Definition;
    fn deref(&self) -> &Definition {
        &self.definition
    }
}
impl Runtime {
    pub(crate) fn audit_scope(
        &self,
        selected: Option<(&'static str, ObjectId)>,
    ) -> effects::AuditScope {
        if !self.audit_scopes {
            return effects::AuditScope::Legacy;
        }
        match selected {
            None => effects::AuditScope::Unscoped,
            Some((table, key)) => effects::AuditScope::Organization {
                table: table.into(),
                key,
            },
        }
    }

    #[cfg(feature = "html")]
    pub fn render(&self, name: &str, data: &Value, status: u16) -> Result<Response> {
        let html = self
            .renderer
            .as_ref()
            .ok_or(Error::NotFound)?
            .render(name, data)?;
        Response::html(status, html)
    }
    #[cfg(not(feature = "html"))]
    pub fn render(&self, _: &str, _: &Value, _: u16) -> Result<Response> {
        Err(Error::NotFound)
    }
}

pub struct Application {
    pub(crate) state: Arc<Runtime>,
    router: Router,
    http_workers: bool,
}

impl Application {
    pub fn auth(&self) -> Result<&Auth> {
        self.state.auth.as_ref().ok_or(Error::NotFound)
    }
    /// Operator-side history lookup. Only expose this to a caller after
    /// enforcing the application's policy for audit access.
    pub async fn audit(&self, resource: &str, id: i64) -> Result<Vec<effects::AuditEntry>> {
        effects::history(
            &self.state.pool,
            resource,
            ObjectId::Integer(Key::new(id)?),
            self.state.audit_scopes,
            self.state.auth.as_ref(),
        )
        .await
    }

    /// Operator-side audit lookup for a model-specific integer or UUID key.
    /// The caller must authorize access before exposing these records.
    pub async fn audit_key<M: Model>(
        &self,
        resource: &str,
        id: impl RecordKey<M>,
    ) -> Result<Vec<effects::AuditEntry>> {
        effects::history(
            &self.state.pool,
            resource,
            id.object_id(),
            self.state.audit_scopes,
            self.state.auth.as_ref(),
        )
        .await
    }
    pub fn jobs(&self) -> Option<Jobs> {
        self.state.jobs.then(|| Jobs(self.state.pool.clone()))
    }
    /// Trusted local operations for registered storage-only models. Resources
    /// exposed through HTTP and mandatory audit models cannot be accessed here.
    pub async fn transaction(&self) -> Result<crate::data::Transaction> {
        self.state.transaction().await
    }
    pub fn client(&self) -> Client {
        Client::new(self.router.clone(), &self.state.origin)
    }
    pub async fn close(self) {
        self.state.metrics.drain();
        if let Some(auth) = &self.state.auth {
            auth.close_mail().await;
        }
        self.state.pool.close().await
    }
    pub async fn cleanup(&self) -> Result<usize> {
        let count = Ok(0usize);
        #[cfg(feature = "images")]
        let count = match self.state.media.values().next() {
            Some(media) => media.cleanup().await,
            None => count,
        };
        #[cfg(feature = "files")]
        if let Some(files) = &self.state.files {
            let documents = files.cleanup(None).await?;
            return Ok(documents + count?);
        }
        count
    }

    /// Serve HTTP without automatically draining notifications, scheduling
    /// or claiming tasks in this process. Requests can still write, enqueue
    /// and perform external work. Explicit worker and job calls are unchanged.
    #[must_use]
    pub fn without_workers(mut self) -> Self {
        self.http_workers = false;
        self
    }

    pub async fn serve(self, addr: SocketAddr) -> Result<()> {
        self.serve_on(tokio::net::TcpListener::bind(addr).await?)
            .await
    }

    pub(crate) async fn serve_on(self, socket: tokio::net::TcpListener) -> Result<()> {
        self.serve_with_shutdown(socket, shutdown()).await
    }

    /// Serve a bound listener until the caller signals shutdown. As with
    /// [Application::serve], configure the browser-facing origin on the app.
    pub async fn serve_with_shutdown(
        self,
        socket: tokio::net::TcpListener,
        signal: impl Future<Output = ()>,
    ) -> Result<()> {
        println!(
            "{} listening on http://{}",
            self.state.title,
            socket.local_addr()?
        );
        self.run_until(Some(socket), signal).await
    }

    /// Run only the durable scheduler and worker, then close this application.
    /// Uses the same shutdown policy as the HTTP server.
    pub async fn worker_with_shutdown(self, signal: impl Future<Output = ()>) -> Result<()> {
        if !self.state.tasks.enabled() {
            self.close().await;
            return Err(Error::Schema("no task handlers registered".into()));
        }
        self.run_until(None, signal).await
    }

    async fn run_until(
        self,
        socket: Option<tokio::net::TcpListener>,
        signal: impl Future<Output = ()>,
    ) -> Result<()> {
        let action = if socket.is_some() {
            "server_shutdown"
        } else {
            "worker_shutdown"
        };
        let state = self.state.clone();
        let (stop, done) = tokio::sync::watch::channel(false);
        let mut http_done = done.clone();
        let mut tasks_done = done.clone();
        let http_stop = stop.clone();
        // Only an HTTP server supplies a socket. The explicitly requested
        // dedicated worker must still run, and never drains local notices.
        let jobs = if socket.is_some() && self.http_workers {
            self.jobs()
        } else {
            None
        };
        let run_tasks = (socket.is_none() || self.http_workers) && self.state.tasks.enabled();
        let lifetime = async move {
            let http = async {
                let Some(socket) = socket else {
                    return Ok(());
                };
                let result = axum::serve(socket, self.router.clone())
                    .with_graceful_shutdown(async move {
                        let _ = http_done.wait_for(|stopped| *stopped).await;
                    })
                    .await;
                http_stop.send_replace(true);
                result
            };
            let notices = async {
                if let Some(jobs) = jobs {
                    deliver_pending(jobs, done).await;
                }
            };
            let worker = async {
                if run_tasks {
                    self.tasks()
                        .run_until(async {
                            let _ = tasks_done.wait_for(|stopped| *stopped).await;
                        })
                        .await;
                }
            };
            let result = tokio::join!(http, notices, worker).0;
            self.close().await;
            result.map_err(Error::from)
        };
        tokio::pin!(lifetime);
        tokio::select! {
            biased;
            _ = signal => {}
            result = &mut lifetime => return result,
        }

        // The budget starts here, not at startup. Sharing one clock prevents
        // successive HTTP, worker, mail and pool drains each taking a full grace.
        let start = std::time::Instant::now();
        state.metrics.drain();
        stop.send_replace(true);
        tracing::info!(action, outcome = "draining", "shutdown requested");
        let result = if let Some(grace) = state.shutdown_timeout {
            match tokio::time::timeout(grace.saturating_sub(start.elapsed()), lifetime).await {
                Ok(result) => result,
                Err(_) => {
                    state.abort_remaining();
                    Err(Error::ShutdownTimeout)
                }
            }
        } else {
            lifetime.await
        };
        let elapsed_us = start.elapsed().as_micros() as u64;
        match &result {
            Ok(()) => tracing::info!(
                action,
                outcome = "drained",
                elapsed_us,
                "shutdown completed"
            ),
            Err(error) => tracing::warn!(
                action,
                outcome = "failed",
                elapsed_us,
                code = crate::operations::log::Failure::from_error(error).0,
                "shutdown incomplete, reconcile outstanding operations and deliveries"
            ),
        }
        result
    }
}

impl Runtime {
    fn abort_remaining(&self) {
        use futures_util::FutureExt as _;
        // Axum runs connections on independent tasks. Dropping just the
        // server future cannot cancel a handler blocked in application code.
        if let Some(abort) = &self.abort_http {
            abort.send_replace(true);
        }
        if let Some(auth) = &self.auth {
            auth.abort_mail();
        }
        // Close admissions synchronously. A caller can still hold an
        // independent transaction, so finish releasing leases asynchronously.
        let pool = self.pool.clone();
        let mut closing = Box::pin(async move { pool.close().await });
        if closing.as_mut().now_or_never().is_none() {
            tokio::spawn(closing);
        }
    }
}

async fn deliver_pending(jobs: Jobs, mut done: tokio::sync::watch::Receiver<bool>) {
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = done.changed() => return,
            _ = tick.tick() => {}
        }
        for _ in 0..16 {
            if *done.borrow() {
                return;
            }
            match jobs.deliver_one().await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    tracing::warn!(code = error.code(), "notification delivery deferred");
                    break;
                }
            }
        }
    }
}

pub(crate) async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {_=tokio::signal::ctrl_c()=>{},_=term.recv()=>{}}
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

type ReceiptKey = (i64, &'static str, Option<ObjectId>);

struct Receipt {
    at: std::time::Instant,
    request: String,
    results: Value,
}
impl Runtime {
    pub fn remember(
        &self,
        actor: &crate::auth::Actor,
        resource: &'static str,
        id: &str,
        results: Value,
    ) -> Result<()> {
        let mut receipts = self.receipts.lock().map_err(|_| Error::Internal)?;
        receipts.retain(|_, v| v.at.elapsed() < Duration::from_secs(300));
        receipts.insert(
            (
                actor.id,
                resource,
                actor.selected_organization().map(|(_, id)| id),
            ),
            Receipt {
                at: std::time::Instant::now(),
                request: id.to_owned(),
                results,
            },
        );
        Ok(())
    }
    pub fn results(
        &self,
        actor: &crate::auth::Actor,
        resource: &'static str,
        id: &str,
    ) -> Result<Value> {
        let receipts = self.receipts.lock().map_err(|_| Error::Internal)?;
        Ok(receipts
            .get(&(
                actor.id,
                resource,
                actor.selected_organization().map(|(_, id)| id),
            ))
            .filter(|v| v.request == id && v.at.elapsed() < Duration::from_secs(300))
            .map(|v| v.results.clone())
            .unwrap_or(Value::Null))
    }
}
