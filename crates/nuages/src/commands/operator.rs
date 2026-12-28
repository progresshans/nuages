//! Parse privileged operations before startup. An operator command borrows
//! the running app until completion. Only the worker takes over shutdown.
use super::{
    App, Application, Error, Output, PathBuf, Result, configured_app, execute, extensions,
    operator_log, with_database,
};
use crate::{Permission, tasks::TaskCommand};

pub(super) enum Operator<'a> {
    Custom(extensions::Handler, &'a [&'a str]),
    Tasks(TaskCommand<'a>),
    Worker,
    Local(Local<'a>),
}

pub(super) enum Local<'a> {
    Staff(&'a str),
    Group {
        username: &'a str,
        group: &'a str,
        permission: &'a str,
    },
    Manager(&'a str, bool),
    Rights {
        username: &'a str,
        model: &'a str,
        grants: Vec<Permission>,
    },
    Verify(&'a str, &'a str),
    #[cfg(feature = "mfa")]
    Mfa(&'a str),
    Jobs,
    Cleanup,
}

fn permissions(input: &str) -> Result<Vec<Permission>> {
    let mut grants = Vec::new();
    if input != "none" {
        for name in input.split(',') {
            let permission = Permission::ALL
                .into_iter()
                .find(|p| p.name() == name)
                .ok_or(Error::Invalid("choose view,add,change,delete or none"))?;
            if grants.contains(&permission) {
                return Err(Error::Invalid("duplicate permission"));
            }
            grants.push(permission);
        }
    }
    Ok(grants)
}

impl<'a> Operator<'a> {
    pub(super) fn parse(args: &[&'a str]) -> Result<Self> {
        let operation = match args {
            ["tasks", "worker"] => return Ok(Self::Worker),
            ["tasks", options @ ..] => return TaskCommand::parse(options).map(Self::Tasks),
            ["jobs"] => Local::Jobs,
            ["cleanup"] => Local::Cleanup,
            ["manage", "staff", name] => Local::Staff(name),
            [
                "manage",
                "staff",
                username,
                "--group",
                group,
                "--grant",
                permission,
            ] => Local::Group {
                username,
                group,
                permission,
            },
            ["manage", "staff", ..] => {
                return Err(Error::Invalid(
                    "use manage staff <user> for staff status, manage rights for personal model grants, or manage staff <user> --group <group> --grant <permission> for the entire group",
                ));
            }
            ["manage", "rights", name, "--manager", mode] => Local::Manager(
                name,
                match *mode {
                    "on" => true,
                    "off" => false,
                    _ => return Err(Error::Invalid("choose on or off")),
                },
            ),
            ["manage", "rights", username, model, value] => Local::Rights {
                username,
                model,
                grants: permissions(value)?,
            },
            ["manage", "verify", name, email] => Local::Verify(name, email),
            #[cfg(feature = "mfa")]
            ["manage", "mfa", name] => Local::Mfa(name),
            #[cfg(not(feature = "mfa"))]
            ["manage", "mfa", _] => {
                return Err(Error::Schema(
                    "enable the mfa feature and configure staff_mfa first".into(),
                ));
            }
            ["manage", ..] => {
                return Err(Error::Invalid(
                    "choose manage staff, rights, verify or mfa. See manage --help",
                ));
            }
            _ => return Err(Error::Invalid("unknown management command. See --help")),
        };
        Ok(Self::Local(operation))
    }

    pub(super) fn run(self, app: App) -> Result<Output> {
        let app = with_database(app)?;
        let app = if matches!(&self, Self::Local(_)) {
            app
        } else {
            configured_app(app)?
        };
        operator_log();
        execute(async {
            let project = app.for_cli(PathBuf::from(".local/mail")).project(".")?;
            let application = project.start().await?;
            let result = match self {
                Self::Custom(run, args) => application.scope(run(&application, args)).await,
                Self::Worker => {
                    return application
                        .worker_with_shutdown(crate::app::shutdown())
                        .await
                        .map(|()| Output::default());
                }
                Self::Tasks(command) => command
                    .run(&application.tasks(), std::io::stdout())
                    .await
                    .map(|()| Output::default()),
                Self::Local(command) => command.execute(&application).await,
            };
            application.close().await;
            result
        })
        .inspect_err(crate::operations::log::management_failure)
    }
}

impl Local<'_> {
    async fn execute(self, application: &Application) -> Result<Output> {
        Ok(match self {
            Self::Staff(name) => {
                let auth = application.auth()?;
                let actor = auth.find_user(name).await?;
                auth.set_staff(actor.id, true).await?;
                Output::line("Staff status enabled. Group memberships unchanged.")
            }
            Self::Group {
                username,
                group,
                permission,
            } => {
                let auth = application.auth()?;
                let actor = auth.find_user(username).await?;
                auth.provision_staff(actor.id, group, permission).await?;
                Output::line("Staff status enabled. Permission granted to the entire named group.")
            }
            Self::Rights {
                username,
                model,
                grants,
            } => {
                application.manage_rights(username, model, &grants).await?;
                Output::line("Staff permissions saved. Group grants unchanged.")
            }
            Self::Manager(name, enabled) => {
                let auth = application.auth()?;
                let account = auth.find_user(name).await?;
                auth.set_permission_manager(account.id, enabled).await?;
                Output::line("Staff permissions saved. Group grants unchanged.")
            }
            Self::Verify(name, email) => {
                let auth = application.auth()?;
                let actor = auth.find_user(name).await?;
                auth.set_verified_email(actor.id, email).await?;
                Output::line("Recovery address verified.")
            }
            #[cfg(feature = "mfa")]
            Self::Mfa(name) => {
                enroll(application, name).await?;
                Output::default()
            }
            Self::Jobs => {
                let jobs = application
                    .jobs()
                    .ok_or_else(|| Error::Schema("local notifications are disabled".into()))?;
                let mut count = 0u64;
                while jobs.deliver_one().await? {
                    count += 1;
                }
                Output::line(format!("Delivered {count} notification(s)."))
            }
            Self::Cleanup => Output::line(format!(
                "Cleaned up {} file(s).",
                application.cleanup().await?
            )),
        })
    }
}

// Interactive enrollment needs a live prompt. Do not put the provisioning
// URI, confirmation or recovery codes in a reusable report or log entry.
#[cfg(feature = "mfa")]
async fn enroll(application: &Application, username: &str) -> Result<()> {
    use std::io::Write;
    let auth = application.auth()?;
    let actor = auth.find_user(username).await?;
    let pending = auth.begin_staff_mfa(actor.id).await?;
    let mut out = std::io::stdout();
    writeln!(
        out,
        "Private. Add this account in your authenticator and enter the current code.\n{}",
        pending.provisioning_uri()?
    )?;
    out.flush()?;
    let mut input = String::new();
    std::io::stdin().read_line(&mut input)?;
    let codes = auth.confirm_staff_mfa(pending, input.trim()).await?;
    writeln!(
        out,
        "Previous sessions revoked. Keep the following single-use recovery codes offline."
    )?;
    for code in codes.codes() {
        writeln!(out, "{code}")?;
    }
    Ok(())
}
