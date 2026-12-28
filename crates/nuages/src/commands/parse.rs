//! Route arguments once, before reading settings, binding a socket or
//! choosing an installation. Do not echo values from the argument vector.
use super::{Extensions, checks, migrations};
use crate::{Error, ObjectId, Result, data::MigrationPoint};

pub(super) enum Server<'a> {
    Normal,
    HttpOnly,
    Expanded(MigrationPoint, &'a str),
}

pub(super) enum Command<'a> {
    Help,
    TaskHelp,
    Version,
    Check(checks::Options),
    Describe,
    Schema(&'a str),
    Access,
    Static(&'a str),
    Inspect { tables: &'a [&'a str], json: bool },
    PreviewDelete(&'a str, ObjectId),
    Migrations(migrations::Request<'a>),
    Operator(&'a [&'a str]),
    Extension(&'a [&'a str]),
    Serve(Server<'a>),
}

impl<'a> Command<'a> {
    pub(super) fn parse(args: &'a [&'a str], extensions: &Extensions) -> Result<Self> {
        Ok(match args {
            ["app", rest @ ..] => Self::Extension(rest),
            [name, ..] if extensions.contains(name) => Self::Extension(args),
            ["tasks", "list", "--help" | "-h"] => Self::TaskHelp,
            ["-h" | "--help" | "help"]
            | [_, "--help" | "-h"]
            | [
                "migrations" | "manage" | "schema" | "tasks",
                _,
                ..,
                "--help" | "-h",
            ] => Self::Help,
            ["-V" | "--version"] => Self::Version,
            ["check", options @ ..] => Self::Check(checks::Options::parse(options)?),
            ["describe"] => Self::Describe,
            ["schema", "init", model] => Self::Schema(model),
            ["schema", "access"] => Self::Access,
            ["schema", ..] => {
                return Err(Error::Invalid(
                    "use schema init <app.Model> or schema access",
                ));
            }
            ["collectstatic", directory] => Self::Static(directory),
            ["preview-delete", model, key] => Self::PreviewDelete(model, key.parse()?),
            ["preview-delete", ..] => {
                return Err(Error::Invalid(
                    "use preview-delete <app.Model> <id> to inspect managed references",
                ));
            }
            ["inspectdb", "--json", tables @ ..] => Self::Inspect { tables, json: true },
            ["inspectdb", tables @ ..] => Self::Inspect {
                tables,
                json: false,
            },
            ["migrations", values @ ..] => Self::Migrations(migrations::Request::parse(values)?),
            [] | ["run"] => Self::Serve(Server::Normal),
            ["run", "--no-workers"] => Self::Serve(Server::HttpOnly),
            ["run", "--expanded-from", point, "--through", pin] => {
                Self::Serve(Server::Expanded(point.parse()?, pin))
            }
            ["run", ..] => {
                return Err(Error::Invalid(
                    "use run [--no-workers] or run --expanded-from SOURCE --through CHECKSUM",
                ));
            }
            ["manage", "staff", _]
            | ["manage", "staff", _, "--group", _, "--grant", _]
            | ["manage", "rights", _, _, _]
            | ["manage", "verify", _, _]
            | ["manage", "mfa", _]
            | ["jobs" | "cleanup"]
            | ["tasks", ..] => Self::Operator(args),
            ["manage", "staff", ..] => {
                return Err(Error::Invalid(
                    "use manage staff <user> for staff status, manage rights for personal model grants, or manage staff <user> --group <group> --grant <permission> for the entire group",
                ));
            }
            ["manage", ..] => {
                return Err(Error::Invalid(
                    "choose manage staff, rights, verify or mfa. See manage --help",
                ));
            }
            _ => {
                return Err(Error::Invalid(
                    "unknown command or missing argument. See --help",
                ));
            }
        })
    }
}
