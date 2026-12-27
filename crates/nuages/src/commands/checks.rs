//! Local operator checks. Parse all flags before reading optional settings
//! and never include error chains or the raw environment in either format.
use super::{App, Error, Result, bind_address, execute, option};
use crate::{Check, Database};
use serde_json::json;

#[derive(Default)]
struct Options {
    json: bool,
    deploy: bool,
    database: bool,
}

impl Options {
    fn parse(mut args: &[&str]) -> Result<Self> {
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

pub(super) fn run(mut app: App, args: &[&str]) -> Result<()> {
    let options = Options::parse(args)?;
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
        database = match execute(project.check_database()) {
            Ok(()) => "passed",
            Err(_) => {
                issues.push(Check::error(
                    "nuages.database.verify",
                    "Unable to verify the installed schema.",
                    "Check connectivity and run nuages migrations constraints --verify for details.",
                ));
                "failed"
            }
        };
    }
    let ok = !issues.iter().any(Check::is_error);
    if options.json {
        let binary = std::env::current_exe().ok();
        let binary = binary
            .as_deref()
            .and_then(|path| path.file_name()?.to_str());
        println!(
            "{}",
            json!({
                "version": 1, "nuages": env!("CARGO_PKG_VERSION"), "binary": binary,
                "ok": ok, "deploy": options.deploy, "database": database, "engine": engine,
                "issues": issues,
            })
        );
    } else {
        for issue in issues {
            eprintln!("{issue}");
        }
        if options.database {
            println!(
                "Database check ({}) {database}.",
                engine.unwrap_or("no connection")
            );
        }
        if ok {
            println!("Application checks passed.");
        }
    }
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid("application checks failed"))
    }
}
