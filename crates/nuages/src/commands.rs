//! Both the standalone app and `nuages` invoke this command dispatcher.
//! Declaration and migration-file commands never open a database connection.
use std::{env, net::SocketAddr, path::PathBuf};

use crate::{App, Application, Error, Result};

const HELP: &str = "\
Run with cargo run -- <command> in the project root.

  check | describe | schema init <model>
  migrations make | plan [--reverse] | apply | revert | status
      Review and revert the last applied reversible index migration
  migrations merge <incoming-migrations> [--write]
      Preview additions from an unapplied branch, or append one new history file
  manage staff <user> <permission>
      Promote an existing user, add them to editors, and grant the permission
      to the entire editors group. Affected users must sign in again.
  manage verify <user> <email>
      Set a verified recovery address for an existing local account.
  jobs       Deliver ready local notifications.
  cleanup    Remove eligible unused attachments.
  run        Start the development server. This is the default command.

DATABASE_URL selects a configured server or SQLite file.
NUAGES_BIND defaults to 127.0.0.1:8000. NUAGES_ORIGIN takes precedence
over App::origin and defaults to HTTP on the bound address. Set the trusted
public origin explicitly behind a proxy.";

fn option(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) if !value.is_empty() => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        _ => Err(Error::Schema(format!(
            "{name} must contain a nonempty UTF-8 value"
        ))),
    }
}

fn configured_app(app: App) -> Result<App> {
    Ok(match option("NUAGES_ORIGIN")? {
        Some(origin) => app.origin(&origin),
        None => app,
    })
}

fn server_log() {
    use tracing_subscriber::{filter::filter_fn, prelude::*};

    // Do not enable SQL, URI or body logging through an ambient RUST_LOG.
    // Only library events with the known request and worker fields are safe.
    let allowed = filter_fn(|event| {
        event.is_event()
            && matches!(
                event.target(),
                "nuages::web::dispatch" | "nuages::app" | "nuages::resource::command"
            )
            && event.fields().iter().all(|field| {
                matches!(
                    field.name(),
                    "message" | "request_id" | "route" | "status" | "elapsed_us" | "code"
                )
            })
    });
    // A caller that already installed a subscriber owns its policy.
    let _ = tracing_subscriber::registry()
        .with(allowed)
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_writer(std::io::stderr),
        )
        .try_init();
}

fn execute(task: impl Future<Output = Result<()>>) -> Result<()> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(Error::Schema(
            "App::run owns the runtime. Use Project::start in an async caller.".into(),
        ));
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(task)
}

pub(crate) fn run(app: App) -> Result<()> {
    let argv = env::args_os()
        .skip(1)
        .map(|s| {
            s.into_string()
                .map_err(|_| Error::Invalid("non-UTF-8 command argument"))
        })
        .collect::<Result<Vec<_>>>()?;
    let args: Vec<_> = argv.iter().map(String::as_str).collect();
    // Only commands that interact with the live app read a database URL.
    // Declarations, schema drafts and migration files need no credentials.
    let app = if matches!(
        args.as_slice(),
        [] | ["run"]
            | ["migrations", "apply" | "plan" | "revert" | "status"]
            | ["migrations", "plan", "--reverse"]
            | ["manage", ..]
            | ["jobs" | "cleanup" | "check"]
    ) {
        match option("DATABASE_URL")? {
            Some(url) => app.database_url(&url),
            None => app,
        }
    } else {
        app
    };
    match args.as_slice() {
        ["-h" | "--help" | "help"] | [_, "--help" | "-h"] => {
            println!("{HELP}")
        }
        ["-V" | "--version"] => println!("nuages {}", env!("CARGO_PKG_VERSION")),
        ["check"] => {
            configured_app(app)?.project(".")?;
            println!("Application checks passed.");
        }
        ["describe"] => {
            let app = configured_app(app)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&app.project(".")?.describe())?
            );
        }
        ["schema", "init", model] => println!("{}", app.project(".")?.schema(model)?),
        ["migrations", "merge", source] | ["migrations", "merge", source, "--write"]
            if !source.starts_with('-') =>
        {
            let project = app.project(".")?;
            if args.len() == 3 {
                print!("{}", project.migrations().preview_merge(source)?);
            } else {
                match project.migrations().merge_from(source)? {
                    Some(file) => println!("Created {}", file.display()),
                    None => println!("No missing changes."),
                }
            }
        }
        ["migrations", "make"] => {
            let project = app.project(".")?;
            match project.migrations().make()? {
                Some(file) => println!("Created {}", file.display()),
                None => println!("No storage changes."),
            }
        }
        ["migrations", "plan", "--reverse"]
        | ["migrations", "plan" | "apply" | "revert" | "status"] => {
            let command = if args.len() == 3 {
                "plan-reverse"
            } else {
                args[1]
            };
            let project = app.project(".")?;
            return execute(async {
                println!("{}", project.migration_command(command).await?);
                Ok(())
            });
        }
        [] | ["run"] => {
            let addr: SocketAddr = option("NUAGES_BIND")?
                .as_deref()
                .unwrap_or("127.0.0.1:8000")
                .parse()
                .map_err(|_| Error::Schema("NUAGES_BIND must be an IP address and port".into()))?;
            let app = configured_app(app)?.for_cli(PathBuf::from(".local/mail"));
            server_log();
            return execute(async {
                // Bind once so :0 gets the same port in the trusted origin,
                // generated links and the actual listening socket.
                let listener = tokio::net::TcpListener::bind(addr).await?;
                let project = app.listener_origin(listener.local_addr()?).project(".")?;
                project.start().await?.serve_on(listener).await
            });
        }
        ["manage", "staff" | "verify", _, _] | ["jobs" | "cleanup"] => {
            let project = app.for_cli(PathBuf::from(".local/mail")).project(".")?;
            return execute(async {
                let application = project.start().await?;
                let result = manage(&application, &args).await;
                application.close().await;
                result
            });
        }
        _ => {
            return Err(Error::Invalid(
                "unknown command or missing argument. See --help",
            ));
        }
    }
    Ok(())
}

async fn manage(application: &Application, args: &[&str]) -> Result<()> {
    match args {
        ["manage", "staff", username, permission] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            auth.provision_staff(actor.id, "editors", permission)
                .await?;
            println!("Staff account and editors group permission provisioned.");
        }
        ["manage", "verify", username, email] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            auth.set_verified_email(actor.id, email).await?;
            println!("Recovery address verified.");
        }
        ["jobs"] => {
            let jobs = application
                .jobs()
                .ok_or_else(|| Error::Schema("local notifications are disabled".into()))?;
            let mut count = 0u64;
            while jobs.deliver_one().await? {
                count += 1;
            }
            println!("Delivered {count} notification(s).");
        }
        ["cleanup"] => println!("Cleaned up {} file(s).", application.cleanup().await?),
        _ => return Err(Error::Invalid("unknown management command")),
    }
    Ok(())
}
