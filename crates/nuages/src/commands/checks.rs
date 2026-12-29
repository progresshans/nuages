//! Local operator checks. Parse all flags before reading optional settings
//! and never include error chains or the raw environment in either format.
use super::{App, Error, Output, Result, bind_address, execute, option};
use crate::{Check, Database, Project};
use serde_json::json;

#[derive(Default)]
pub(super) struct Options {
    json: bool,
    deploy: bool,
    database: bool,
}

impl Options {
    pub(super) fn parse(mut args: &[&str]) -> Result<Self> {
        let mut flags = Self::default();
        let mut format = false;
        while !args.is_empty() {
            args = match args {
                ["--database", rest @ ..] if !flags.database => {
                    flags.database = true;
                    rest
                }
                ["--deploy", rest @ ..] if !flags.deploy => {
                    flags.deploy = true;
                    rest
                }
                ["--format", name @ ("human" | "json"), rest @ ..] if !format => {
                    format = true;
                    flags.json = *name == "json";
                    rest
                }
                _ => {
                    return Err(Error::Invalid(
                        "usage: check [--deploy] [--database] [--format human|json]",
                    ));
                }
            };
        }
        Ok(flags)
    }
}

fn migration_files() -> Check {
    Check::database_verification(
        "migration_files",
        "The local migration history could not be validated against this application.",
        "Run nuages migrations check. Restore the release's original files or review unrecorded changes with nuages migrations make --dry-run.",
    )
}

fn unavailable() -> Check {
    Check::database_verification(
        "database_unavailable",
        "The database was unavailable for verification.",
        "Check that the selected database exists and is accessible. Review the SQLite path or the server address, TLS trust, access and lock availability.",
    )
}

fn incomplete() -> Check {
    Check::database_verification(
        "inspection_incomplete",
        "Database verification could not finish.",
        "Check runtime resources and catalog read permissions, then retry nuages check --database.",
    )
}

// The stage and typed error variant are evidence. Never infer a cause from
// driver prose or print a database error, path, URL or migration text.
async fn verify_database(project: &Project) -> Option<Check> {
    if project.migrations().check_history().is_err() {
        return Some(migration_files());
    }
    let Ok(plan) = project.constraint_plan() else {
        return Some(migration_files());
    };
    if !plan.engine_supports_partial_index
        && plan
            .models
            .values()
            .any(|m| !m.conditional_unique.is_empty())
    {
        return Some(Check::database_verification(
            "unsupported_constraints",
            "The configured engine cannot enforce a declared conditional unique index.",
            "Review nuages migrations constraints and choose a supported engine or an explicit alternative before applying migrations.",
        ));
    }
    let Ok(pool) = project.catalog_pool().await else {
        return Some(unavailable());
    };
    match project.verify_constraints_on(plan, pool).await {
        Ok(_) => None,
        Err(Error::Unavailable | Error::LockBusy | Error::Timeout) => Some(unavailable()),
        Err(Error::Schema(_)) => Some(Check::database_verification(
            "installed_schema",
            "The installed schema or migration history did not pass verification.",
            "Compare nuages migrations status with the release and run nuages migrations constraints --verify. Review nuages migrations plan before changing the database.",
        )),
        Err(_) => Some(incomplete()),
    }
}

pub(super) fn run(mut app: App, options: Options) -> Result<Output> {
    let mut issues = Vec::new();
    match option("NUAGES_ORIGIN") {
        Ok(Some(value)) => app = app.origin(&value),
        Ok(None) => (),
        Err(_) => issues.push(Check::error(
            "nuages.app.origin",
            "Invalid public origin setting.",
            "Provide a nonempty UTF-8 origin or unset NUAGES_ORIGIN.",
        )),
    }
    if options.deploy {
        match bind_address() {
            Ok(addr) => app = app.listener_origin(addr),
            Err(_) => issues.push(Check::error(
                "nuages.deploy.bind",
                "Invalid listener address.",
                "Use an IP address and port in NUAGES_BIND.",
            )),
        }
    }
    if options.database {
        match option("DATABASE_URL")
            .and_then(|url| url.as_deref().map(Database::from_url).transpose())
        {
            Ok(Some(db)) => app = app.database(db),
            Ok(None) => (),
            Err(_) => issues.push(Check::database_url()),
        }
    }
    let (declarations, project) = app.inspect_settings(".".into(), options.deploy);
    issues.extend(declarations);
    let (request_admission, password_capacity) = if options.deploy
        && let Some(project) = &project
    {
        (
            Some(project.request_admission()),
            project.password_capacity()?,
        )
    } else {
        (None, None)
    };
    let mut engine = None;
    let mut database = if options.database {
        "skipped"
    } else {
        "not_requested"
    };
    if options.database
        && !issues.iter().any(Check::is_error)
        && let Some(project) = project
    {
        engine = Some(project.database_dialect().name());
        database = match execute(async { Ok(verify_database(&project).await) }) {
            Ok(None) => "passed",
            Ok(Some(issue)) => {
                issues.push(issue);
                "failed"
            }
            Err(_) => {
                issues.push(incomplete());
                "failed"
            }
        };
    }
    let ok = !issues.iter().any(Check::is_error);
    let mut output = if options.json {
        let binary = std::env::current_exe().ok();
        let binary = binary
            .as_deref()
            .and_then(|path| path.file_name()?.to_str());
        let mut report = json!({
            "version": 1, "nuages": env!("CARGO_PKG_VERSION"), "binary": binary,
            "ok": ok, "deploy": options.deploy, "database": database, "engine": engine,
            "issues": issues,
        });
        if let Some(admission) = request_admission {
            report["request_admission"] = json!(admission);
        }
        if let Some(capacity) = password_capacity {
            report["password_capacity"] = json!(capacity);
        }
        Output::line(report)
    } else {
        let mut output = Output::default();
        for issue in issues {
            output.diagnostic(issue);
        }
        if let Some(admission) = request_admission {
            let active = admission
                .active
                .map_or_else(|| "unset".to_owned(), |n| n.to_string());
            output.push(format!(
                "HTTP request admission (active={active}, queued={}, read_reserve={}, write_reserve={}, wait_timeout={:?}).",
                admission.queued, admission.read_reserve, admission.write_reserve, admission.wait_timeout,
            ));
        }
        if let Some(capacity) = password_capacity {
            let queue = capacity
                .queue_capacity
                .map_or_else(|| "unset".to_owned(), |n| n.to_string());
            let wait = capacity
                .max_wait
                .map_or_else(|| "unset".to_owned(), |d| format!("{d:?}"));
            output.push(format!(
                "Password capacity per Auth (workers={}, queue_capacity={queue}, max_wait={wait}, nominal peak Argon2 memory={} MiB).",
                capacity.workers, capacity.peak_argon2_mib,
            ));
        }
        if options.database {
            output.push(format!(
                "Database check ({}) {database}.",
                engine.unwrap_or("no connection")
            ));
        }
        if ok {
            output.push("Application checks passed.");
        }
        output
    };
    if !ok {
        output = output.failed(Error::Invalid("application checks failed"));
    }
    Ok(output)
}
