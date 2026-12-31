//! Resolve the registrations to a project once, without opening the DB.
//! Keep module order stable for existing installations.
use super::{
    Accounts, App, Check, Definition, Error, Kind, LOCAL_ORIGIN, Migrations, PathBuf, Project,
    Registry, Result,
};
use crate::{
    effects, spec,
    web::{self, BodyKind, Endpoint, Format, Response},
};
use axum::http::Method;
use std::sync::Arc;

impl App {
    pub(super) fn assemble(mut self, root: PathBuf, issues: &mut Vec<Check>) -> Result<Project> {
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
        let admin_homes = reg.install_sites(self.api_only, self.accounts.is_some(), issues)?;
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
        self.accounts = self.accounts.map(|a| a.for_web(html, &public_origin));
        if let Some(accounts) = &mut self.accounts {
            accounts.validate().inspect_err(|_| {
                issues.push(Check::error(
                    "nuages.accounts.settings",
                    "Invalid account configuration.",
                    "Check account limits, identity settings and the enabled delivery channels.",
                ));
            })?;
            migrations = reg.install_accounts(accounts, &public_origin, html, migrations)?;
        }
        let (migrations, audit) = reg.install_storage(
            migrations,
            #[cfg(feature = "cache")]
            self.cache.is_some(),
        )?;
        #[cfg(feature = "html")]
        assets.install(&mut reg.endpoints);
        reg.finish_routes(
            self.api_only,
            issues,
            #[cfg(feature = "i18n")]
            &locales,
        )?;
        let api = spec::document(
            &self.title,
            secure,
            self.accounts.as_ref(),
            &reg.endpoints,
            &reg.catalog.languages,
        )?;
        let project = Project {
            diagnostics: Vec::new(),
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
                admission: self.admission,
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
                audit,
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
}

impl Registry {
    fn install_sites(
        &mut self,
        api_only: bool,
        accounts: bool,
        issues: &mut Vec<Check>,
    ) -> Result<crate::resource::site::HomeLinks> {
        self.sites.validate_bindings()?;
        let admin_homes = if api_only {
            Default::default()
        } else {
            std::mem::take(&mut self.sites).install(&mut self.endpoints)?
        };
        if api_only {
            self.endpoints.retain(|e| e.format != Format::Html);
            self.home = None;
        }
        let mut dependency = None;
        for ep in self
            .endpoints
            .iter()
            .filter(|ep| !self.commands && ep.webhook().is_some())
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
        if !accounts {
            let missing = || Error::Schema("this resource requires accounts".into());
            let account = || {
                Check::error(
                    "nuages.accounts.required",
                    "This registration requires accounts.",
                    "Configure App::accounts or remove the protected registration.",
                )
            };
            if let Some((model, origin)) = self.account_model {
                issues.push(account().subject(model).at(origin));
                dependency.get_or_insert(origin.explain(missing(), "model", model));
            }
            for ep in self
                .endpoints
                .iter()
                .filter(|ep| ep.service().is_some_and(|s| !s.public))
            {
                issues.push(account().subject(&ep.name).at(ep.origin));
                dependency.get_or_insert(ep.origin.explain(missing(), "route", &ep.name));
            }
            if self.requires_accounts && dependency.is_none() {
                issues.push(account());
                dependency = Some(missing());
            }
        }
        if let Some(error) = dependency {
            let _ = self.catalog.index(&mut self.endpoints, issues);
            return Err(error);
        }
        if let Some(base) = admin_homes.get(&None)
            && !self.staff_models.is_empty()
        {
            crate::resource::access::install(&mut self.endpoints, base);
        }
        Ok(admin_homes)
    }

    fn install_accounts(
        &mut self,
        accounts: &mut Accounts,
        public_origin: &str,
        html: bool,
        mut migrations: Migrations,
    ) -> Result<Migrations> {
        let storage = &self.access.direct;
        accounts.check_profile_resource(&self.access)?;
        for plan in &self.memberships {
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
        accounts.bind_tokens(public_origin, &self.endpoints)?;
        for m in self.models.values() {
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
                    || (m.account_reference)(f.name) != Some(accounts.reference_type(f.nullable))
                {
                    return Err(Error::Schema(format!(
                        "{}.{} must refer to the configured Rust account type",
                        m.rust_name, f.name
                    )));
                }
            }
        }
        migrations = migrations.module("accounts", accounts.schema()?);
        if !self.access.session_keys.is_empty() {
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
        web::register_accounts(&mut self.endpoints, accounts, html);
        Ok(migrations)
    }

    fn install_storage(
        &self,
        mut migrations: Migrations,
        #[cfg(feature = "cache")] cache_enabled: bool,
    ) -> Result<(Migrations, bool)> {
        #[cfg(feature = "images")]
        if self
            .access
            .command_image
            .is_some_and(|ty| !self.access.direct.contains(&ty))
        {
            return Err(Error::Schema(
                "command image owner must be a registered storage model".into(),
            ));
        }
        #[cfg(feature = "images")]
        if self.access.command_image.is_none()
            && self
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
        let audit = self.commands
            || self.resource_audit
            || self.audit_scopes
            || self.models.values().any(|m| m.audit);
        #[cfg(feature = "images")]
        let attachments = !self.image_options.is_empty();
        #[cfg(not(feature = "images"))]
        let attachments = false;
        if (audit || self.jobs || attachments)
            && self
                .models
                .values()
                .any(|m| m.fields.iter().any(|f| f.kind == Kind::UuidKey))
        {
            migrations = migrations.module("uuid_target", effects::UUID_SCHEMA);
        }
        if audit {
            migrations = migrations.module("audit", effects::AUDIT_SCHEMA);
        }
        if self.audit_scopes {
            migrations = migrations.module("audit_scope", effects::scope::SCHEMA);
        }
        #[cfg(feature = "cache")]
        if cache_enabled {
            migrations = migrations.module("cache_generation", crate::cache::SCHEMA);
        }
        if self.jobs {
            migrations = migrations.module("outbox", effects::JOB_SCHEMA);
        }
        self.tasks.validate()?;
        if self.tasks.enabled() {
            migrations = migrations.task_queue();
        }
        #[cfg(feature = "images")]
        if !self.image_options.is_empty() {
            migrations = migrations.module("media", crate::media::SCHEMA);
        }
        #[cfg(feature = "files")]
        if self.files.enabled() {
            migrations = migrations.module("attachments", crate::attachments::SCHEMA);
        }
        for info in self.models.values() {
            migrations = (info.register)(migrations)
        }
        Ok((migrations, audit))
    }

    fn finish_routes(
        &mut self,
        api_only: bool,
        issues: &mut Vec<Check>,
        #[cfg(feature = "i18n")] locales: &crate::i18n::Catalog,
    ) -> Result<()> {
        if let Some(ref home) = self.home
            && home != "/"
            && !self.endpoints.iter().any(|e| e.path == "/")
        {
            self.endpoints.push(Endpoint::new(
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
        self.endpoints.push(Endpoint::new(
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
        self.catalog.languages = vec!["ko", "en"];
        #[cfg(feature = "i18n")]
        self.catalog.languages.extend(
            locales
                .labels()
                .map(|(tag, _)| tag)
                .filter(|t| !matches!(*t, "ko" | "en")),
        );
        self.catalog.index(&mut self.endpoints, issues)?;
        if !api_only {
            self.profile.resolve(&self.catalog, &self.endpoints)?;
        }
        self.cors.resolve(&self.catalog, &self.endpoints).inspect_err(|_| {
            issues.push(Check::error(
                "nuages.cors.operation",
                "Invalid cross-origin route configuration.",
                "Use qualified API route names and one grant per origin with the required request headers.",
            ));
        })?;
        Ok(())
    }
}
