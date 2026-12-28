//! Both the standalone app and `nuages` invoke this command dispatcher.
//! Declaration and migration-file commands never open a database connection.
use std::{env, net::SocketAddr, path::PathBuf};

use crate::{App, Application, Error, Result};

mod checks;
mod extensions;
pub use extensions::AppModule;
pub(crate) use extensions::Extensions;

mod help;
mod migrations;
mod operator;
mod output;
mod parse;
use help::HELP;
use output::Output;
use parse::{Command, Server};

#[cfg(all(test, feature = "sqlite"))]
mod tests;

fn option(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) if !value.is_empty() => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        _ => Err(Error::Schema(format!(
            "{name} must contain a nonempty UTF-8 value"
        ))),
    }
}

fn with_database(app: App) -> Result<App> {
    Ok(match option("DATABASE_URL")? {
        Some(url) => app.database_url(&url),
        None => app,
    })
}

fn configured_app(app: App) -> Result<App> {
    Ok(match option("NUAGES_ORIGIN")? {
        Some(origin) => app.origin(&origin),
        None => app,
    })
}

fn bind_address() -> Result<SocketAddr> {
    option("NUAGES_BIND")?
        .as_deref()
        .unwrap_or("127.0.0.1:8000")
        .parse()
        .map_err(|_| Error::Schema("NUAGES_BIND must be an IP address and port".into()))
}

// Do not enable SQL, URI or body logging through an ambient RUST_LOG.
pub(crate) fn operator_event(event: &tracing::Metadata<'_>) -> bool {
    event.is_event()
        && matches!(
            event.target(),
            "nuages::web::dispatch"
                | "nuages::app"
                | "nuages::tasks::worker"
                | "nuages::resource::command"
                | "nuages::operations::log"
        )
        && event.fields().iter().all(|field| {
            matches!(
                field.name(),
                "message"
                    | "request_id"
                    | "route"
                    | "status"
                    | "elapsed_us"
                    | "code"
                    | "outcome"
                    | "denied_items"
                    | "failed_items"
                    | "operation_id"
                    | "action"
            ) || (event.target() == "nuages::tasks::worker"
                && matches!(field.name(), "task_id" | "attempt" | "reason"))
        })
}

fn operator_log() {
    use tracing_subscriber::{filter::filter_fn, prelude::*};

    let allowed = filter_fn(operator_event);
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

fn execute<T>(task: impl Future<Output = Result<T>>) -> Result<T> {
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
    let command = Command::parse(&args, &app.registry.extensions)?;
    command
        .run(app)?
        .write(std::io::stdout().lock(), std::io::stderr().lock())
}

impl Command<'_> {
    fn run(self, app: App) -> Result<Output> {
        match self {
            Self::Help => {
                let mut output = Output::line(HELP);
                app.registry.extensions.help(&mut output);
                Ok(output)
            }
            Self::TaskHelp => Ok(Output::line(crate::tasks::LIST_HELP)),
            Self::Version => Ok(Output::line(concat!("nuages ", env!("CARGO_PKG_VERSION")))),
            Self::Check(options) => checks::run(app, options),
            Self::Describe => Output::json(configured_app(app)?.project(".")?.describe()),
            Self::Schema(model) => Ok(Output::line(app.project(".")?.schema(model)?)),
            Self::Access => Output::json(app.project(".")?.access_plan()),
            Self::Static(directory) => {
                let count = app.project(".")?.collect_static(directory)?;
                Ok(Output::line(format!(
                    "Collected {count} public files. Mount {directory} at /static/."
                )))
            }
            Self::Inspect { tables, json } => {
                let project = with_database(app)?.project(".")?;
                execute(async {
                    if json {
                        return Output::json(project.inspect_db_report(tables).await?);
                    }
                    let draft = project.inspect_db(tables).await?;
                    let empty = draft.source.is_empty();
                    let mut output = Output::text(draft.source);
                    for warning in draft.warnings {
                        output.diagnostic(format!("Warning: {warning}"));
                    }
                    if empty {
                        output = output
                            .failed(Error::Schema("no supported user tables to draft".into()));
                    }
                    Ok(output)
                })
            }
            Self::PreviewDelete(model, key) => {
                let project = with_database(app)?.project(".")?;
                execute(async { Output::json(project.preview_delete(model, key).await?) })
            }
            Self::Migrations(request) => request.run(app),
            Self::Extension(values) => extensions::run(app, values),
            Self::Operator(args) => {
                operator::run(with_database(app)?, args, None)?;
                Ok(Output::default())
            }
            Self::Serve(mode) => {
                mode.serve(app)?;
                Ok(Output::default())
            }
        }
    }
}

impl Server<'_> {
    fn serve(self, app: App) -> Result<()> {
        let addr = bind_address()?;
        let app = configured_app(with_database(app)?)?.for_cli(PathBuf::from(".local/mail"));
        operator_log();
        execute(async {
            // Bind once so :0 gets the same port in the trusted origin,
            // generated links and the actual listening socket.
            let listener = tokio::net::TcpListener::bind(addr).await.map_err(|error| {
                if error.kind() == std::io::ErrorKind::AddrInUse {
                    Error::Schema("listener address in use. Stop the other listener or set NUAGES_BIND to a free address and port".into())
                } else {
                    Error::Io(error)
                }
            })?;
            let project = app.listener_origin(listener.local_addr()?).project(".")?;
            let server = match self {
                Self::Expanded(from, pin) => project.start_during_expansion(from, pin).await?,
                Self::HttpOnly => project.start().await?.without_workers(),
                Self::Normal => project.start().await?,
            };
            server.serve_on(listener).await
        })
    }
}
