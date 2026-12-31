//! Operator diagnostics contain fixed guidance and declaration identifiers.
//! Never serialize the underlying error, URL, field value or full source path.
use super::{App, Error, PathBuf, Project, Registration, Result, Uri};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Severity {
    Warning,
    Error,
}

/// A local application check. Give a module's diagnostics a stable prefix,
/// e.g. `billing.currency`. Messages and hints must be safe to log.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Check {
    code: &'static str,
    severity: Severity,
    message: &'static str,
    hint: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<Registration>,
    #[serde(skip_serializing_if = "Option::is_none")]
    related: Option<Registration>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reports: Vec<&'static str>,
    #[serde(skip)]
    deploy_only: bool,
}

impl Check {
    /// Block project construction for a violated application invariant.
    pub fn error(code: &'static str, message: &'static str, hint: &'static str) -> Self {
        Self {
            code,
            severity: Severity::Error,
            message,
            hint,
            detail: None,
            subject: None,
            location: None,
            related: None,
            reports: Vec::new(),
            deploy_only: false,
        }
    }

    /// Report a condition without blocking project construction.
    pub fn warning(code: &'static str, message: &'static str, hint: &'static str) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(code, message, hint)
        }
    }

    /// Include this issue only in `check --deploy`. Ordinary app startup
    /// does not enforce an operator's deployment checks.
    pub fn deploy_only(mut self) -> Self {
        self.deploy_only = true;
        self
    }

    pub fn code(&self) -> &'static str {
        self.code
    }
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }

    /// Named reads available when a mounted resource precludes direct
    /// storage access. Their ordinary per-request policies still apply.
    pub fn reports(&self) -> &[&'static str] {
        &self.reports
    }

    pub(super) fn named_reports(mut self, names: impl Iterator<Item = &'static str>) -> Self {
        self.reports = names.filter(|name| identifier(name)).collect();
        self
    }

    pub(crate) fn subject(mut self, name: &str) -> Self {
        // Only a symbolic declaration name. Bad input may be a literal URL.
        if identifier(name) {
            self.subject = Some(name.to_owned());
        }
        self
    }

    pub(crate) fn at(mut self, registration: Registration) -> Self {
        self.location = (registration.line != 0).then_some(registration);
        self
    }

    pub(crate) fn related(mut self, registration: Registration) -> Self {
        self.related = (registration.line != 0).then_some(registration);
        self
    }

    pub(super) fn declaration(kind: &str, name: &str) -> Self {
        match kind {
            "route" => Self::error(
                "nuages.route.definition",
                "Invalid service declaration.",
                "Check the request body, method, captures, public access and query parameters.",
            ),
            "form" => Self::error(
                "nuages.form.definition",
                "Invalid form declaration.",
                "Check distinct input names, field types and form endpoints.",
            ),
            "model" => Self::error(
                "nuages.model.definition",
                "Invalid model or resource declaration.",
                "Check the model fields, schema, policies and unique resource names.",
            ),
            _ => Self::error(
                "nuages.health.definition",
                "Invalid health check declaration.",
                "Choose a path prefix ending in / and a positive timeout.",
            ),
        }
        .subject(name)
    }

    pub(crate) fn database_verification(
        detail: &'static str,
        message: &'static str,
        hint: &'static str,
    ) -> Self {
        Self {
            detail: Some(detail),
            ..Self::error("nuages.database.verify", message, hint)
        }
    }

    pub(crate) fn database_url() -> Self {
        Self::error(
            "nuages.database.url",
            "Invalid database configuration.",
            "Check the selected driver's Cargo feature and DATABASE_URL format.",
        )
    }

    pub(crate) fn module(name: &str) -> Self {
        Self::error(
            "nuages.module.name",
            "Invalid or duplicate module name.",
            "Use a unique dotted identifier for each module.",
        )
        .subject(name)
    }
}

fn identifier(name: &str) -> bool {
    name.split('.').all(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} [{}]",
            if self.is_error() { "Error" } else { "Warning" },
            self.code
        )?;
        if let Some(detail) = self.detail {
            write!(f, " ({detail})")?;
        }
        if let Some(subject) = &self.subject {
            write!(f, " {subject}")?;
        }
        if let Some(location) = self.location {
            write!(f, " at {location}")?;
        }
        if let Some(related) = self.related {
            write!(f, " (also at {related})")?;
        }
        write!(f, " {} {}", self.message, self.hint)?;
        if !self.reports.is_empty() {
            write!(f, " Available reports include {}.", self.reports.join(", "))?;
        }
        Ok(())
    }
}

pub(super) fn public_origin(value: &str) -> Result<Uri> {
    let origin: Uri = value.parse().map_err(|_| Error::Invalid("origin"))?;
    let authority = origin.authority().ok_or(Error::Invalid("origin"))?;
    let secure = origin.scheme_str() == Some("https");
    let local = matches!(authority.host(), "localhost" | "127.0.0.1" | "[::1]");
    if !(secure || (origin.scheme_str() == Some("http") && local))
        || authority.as_str().contains('@')
        || origin.query().is_some()
        || origin.path() != "/"
    {
        return Err(Error::Schema(
            "use an HTTPS origin or a loopback HTTP origin without a path".into(),
        ));
    }
    Ok(origin)
}

impl App {
    /// Attach an issue where the application or one of its modules observes
    /// it. Use separate codes for independent checks. Keep values out of
    /// these operator-facing messages, including during local development.
    #[track_caller]
    pub fn add_check(mut self, check: Check) -> Self {
        let check = if !identifier(check.code)
            || check.code.starts_with("nuages.")
            || check.message.trim().is_empty()
            || check.hint.trim().is_empty()
            || check
                .message
                .chars()
                .chain(check.hint.chars())
                .any(char::is_control)
        {
            Check::error(
                "nuages.check.definition",
                "Invalid application diagnostic.",
                "Use an app-specific code and a single line each for the message and hint.",
            )
        } else {
            check
        }
        .at(Registration::caller());
        if check.is_error() && !check.deploy_only {
            self.failure
                .get_or_insert_with(|| Error::Schema(check.to_string()));
        }
        self.diagnostics.push(check);
        self
    }

    #[track_caller]
    pub(crate) fn reject(&mut self, error: Error, check: Check) {
        self.failure.get_or_insert(error);
        self.diagnostics.push(check.at(Registration::caller()));
    }

    pub(super) fn check_settings(&self, issues: &mut Vec<Check>) -> Result<Uri> {
        let mut failure = None;
        if self
            .shutdown_timeout
            .is_some_and(|d| d.is_zero() || std::time::Instant::now().checked_add(d).is_none())
        {
            issues.push(Check::error(
                "nuages.app.shutdown",
                "Invalid shutdown timeout.",
                "Use a positive duration representable by the local clock.",
            ));
            failure = Some(Error::Invalid(
                "shutdown_timeout requires a positive, representable duration",
            ));
        }
        if let Err(error) = self.admission.validate() {
            issues.push(Check::error(
                "nuages.app.request_admission",
                "Invalid HTTP request admission settings.",
                "Use a positive wait timeout and active count. Keep the sum of the read and write reserves below the active count. Keep the combined count within the platform capacity.",
            ));
            failure.get_or_insert(error);
        }
        for (invalid, setting) in [
            (self.title.trim().is_empty(), "title"),
            (self.connections == 0, "connections"),
            (self.body_limit == 0, "body_limit"),
            (self.read_timeout.is_zero(), "read_timeout"),
        ] {
            if invalid {
                issues.push(
                    Check::error(
                        "nuages.app.setting",
                        "Invalid application setting.",
                        "Provide a visible title and positive limits.",
                    )
                    .subject(setting),
                );
                failure.get_or_insert(Error::Invalid("invalid application settings"));
            }
        }
        let origin = public_origin(self.origin.as_deref().unwrap_or(super::LOCAL_ORIGIN));
        if origin.is_err() {
            issues.push(Check::error(
                "nuages.app.origin",
                "Invalid public origin.",
                "Set NUAGES_ORIGIN to an HTTPS origin or loopback HTTP origin without a path.",
            ));
        }
        failure.map_or(origin, Err)
    }

    /// Resolve all declarations without a database connection. The returned
    /// [Project] keeps warnings for use before a migration or server start.
    pub fn project(self, root: impl Into<PathBuf>) -> Result<Project> {
        self.prepare(root.into(), false).map_err(|(error, _)| error)
    }

    /// Evaluate declarations without a DB connection, server or environment
    /// overrides. The command also offers deployment and live database checks.
    pub fn diagnostics(self, root: impl Into<PathBuf>) -> Vec<Check> {
        match self.prepare(root.into(), false) {
            Ok(project) => project.diagnostics,
            Err((_, issues)) => issues,
        }
    }

    pub(crate) fn inspect_settings(
        self,
        root: PathBuf,
        deploy: bool,
    ) -> (Vec<Check>, Option<Project>) {
        match self.prepare(root, deploy) {
            Ok(project) => (project.diagnostics.clone(), Some(project)),
            Err((_, issues)) => (issues, None),
        }
    }

    // Normal startup, CLI inspection and offline tests share one resolution.
    // Preserve the typed failure for callers of App::project, while the CLI
    // and diagnostics receive only sanitized operator-facing checks.
    fn prepare(
        mut self,
        root: PathBuf,
        deploy: bool,
    ) -> std::result::Result<Project, (Error, Vec<Check>)> {
        self = self.bind_resources();
        let mut issues = std::mem::take(&mut self.diagnostics);
        issues.retain(|issue| deploy || !issue.deploy_only);
        if deploy {
            if self.shutdown_timeout.is_none() {
                issues.push(Check::warning(
                    "nuages.deploy.shutdown",
                    "Shutdown waits indefinitely.",
                    "Review the process manager's grace period and App::shutdown_timeout.",
                ));
            }
            if let Some(accounts) = &self.accounts {
                if accounts.login_limit_unset() {
                    issues.push(Check::warning(
                        "nuages.deploy.login_limit_unset",
                        "No password login failure limit is configured.",
                        "Set Accounts::login_failure_limit or protect all sign-in paths and declare Accounts::external_login_limit.",
                    ));
                } else if accounts.delegates_login_limit() {
                    issues.push(Check::warning(
                        "nuages.deploy.login_limit",
                        "Local password throttling is delegated.",
                        "Verify equivalent protection for every login entry point or set Accounts::login_failure_limit.",
                    ));
                }
            }
            if self
                .accounts
                .as_ref()
                .is_some_and(|accounts| accounts.local_delivery())
            {
                issues.push(Check::warning(
                    "nuages.deploy.mail",
                    "Account mail uses local delivery.",
                    "Configure an external mailer before users need verification or recovery.",
                ));
            }
        }
        let before = issues.len();
        let registration_failure = self.failure.is_some();
        match self.assemble(root, &mut issues) {
            Ok(mut project) => {
                if deploy && !project.definition.secure {
                    issues.push(Check::warning(
                        "nuages.deploy.https",
                        "The public origin uses loopback HTTP.",
                        "Set the trusted external HTTPS origin before serving public requests.",
                    ));
                }
                project.access_notes(&mut issues);
                project.diagnostics = issues;
                Ok(project)
            }
            Err(err) => {
                if !registration_failure && !issues[before..].iter().any(Check::is_error) {
                    issues.push(Check::error("nuages.project.inconsistent", "The declarations cannot build a project.",
                        "Inspect App::project locally for the failing cross-declaration dependency."));
                }
                Err((err, issues))
            }
        }
    }
}

impl Project {
    pub(crate) fn password_capacity(&self) -> Result<Option<crate::auth::PasswordCapacity>> {
        self.accounts
            .as_ref()
            .map(crate::auth::Accounts::effective_password_capacity)
            .transpose()
    }

    /// Warnings from the same offline assembly that produced this project.
    /// Includes neither live database checks nor opt-in deployment checks.
    pub fn diagnostics(&self) -> &[Check] {
        &self.diagnostics
    }

    /// Verify installed migrations and declared keys without applying DDL
    /// or starting the HTTP server, workers or any application command.
    /// Use [Self::verified_constraints] to also retain the checked plan.
    pub async fn check_database(&self) -> Result<()> {
        self.verified_constraints().await.map(drop)
    }
}
