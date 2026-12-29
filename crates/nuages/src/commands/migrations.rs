//! The parser assigns each migration command its configuration boundary.
//! Only configured operations consult DATABASE_URL. The project continues
//! to own the actual database action, including validation and recovery.
pub(super) mod backfill;
mod make;
mod review;
pub(super) use make::Make;

use super::{App, Error, Output, Result, execute, option, with_database};
use crate::{
    Backfill, Project,
    data::{MigrationId, MigrationPoint, Migrations},
};

pub(super) enum Request<'a> {
    Files(Files<'a>),
    Configured(Configured<'a>),
}

pub(super) enum Files<'a> {
    Check,
    Make(Make<'a>),
    Graph(Option<MigrationId>, bool),
    Rollout(MigrationPoint),
    Branch(&'a str, Option<MigrationPoint>),
    Merge(&'a str, Merge<'a>),
    Squash(MigrationPoint, bool),
    BackfillPlan(Backfill),
}

pub(super) enum Configured<'a> {
    Constraints {
        verify: bool,
    },
    Impact(MigrationPoint),
    Status,
    Baseline {
        write: bool,
    },
    RenameGrants {
        from: &'a str,
        to: &'a str,
        apply: bool,
    },
    Backfill(Backfill, backfill::Action<'a>),
    Execute(&'a str, Target),
}

pub(super) enum Target {
    All,
    Squashed,
    Number(usize),
    App(MigrationId),
}

pub(super) enum Merge<'a> {
    Preview,
    Write,
    Ordered,
    WriteOrdered,
    ReviewOrdered,
    Reviewed(&'a str),
    Apps,
    ReviewedApps(&'a str),
}

impl<'a> Request<'a> {
    pub(super) fn parse(args: &'a [&'a str]) -> Result<Self> {
        let files = match args {
            ["check"] => Files::Check,
            ["make", options @ ..] => Files::Make(Make::parse(options)?),
            ["graph"] => Files::Graph(None, false),
            ["graph", "--target", id] => Files::Graph(Some(id.parse()?), false),
            ["graph", "--reverse", "--target", id] => Files::Graph(Some(id.parse()?), true),
            ["rollout", "--from", source] => Files::Rollout(source.parse()?),
            ["branch", path] if !path.starts_with('-') => Files::Branch(path, None),
            ["branch", path, "--at", target] if !path.starts_with('-') => {
                Files::Branch(path, Some(target.parse()?))
            }
            ["squash", end] | ["squash", end, "--write"] => {
                Files::Squash(end.parse()?, args.len() == 3)
            }
            ["merge", path, options @ ..] if !path.starts_with('-') => {
                Files::Merge(path, Merge::parse(options)?)
            }
            ["backfill", operation, model, fields @ ..] => {
                let (request, options) = backfill::request(model, fields)?;
                match backfill::Action::parse(operation, options)? {
                    backfill::Action::Plan => Files::BackfillPlan(request),
                    action => return Ok(Self::Configured(Configured::Backfill(request, action))),
                }
            }
            _ => return Configured::parse(args).map(Self::Configured),
        };
        Ok(Self::Files(files))
    }

    pub(super) fn run(self, app: App) -> Result<Output> {
        match self {
            Self::Files(action) => action.run(&app.project(".")?),
            Self::Configured(action) => {
                let project = with_database(app)?.project(".")?;
                execute(action.run(&project))
            }
        }
    }
}

impl Files<'_> {
    fn run(self, project: &Project) -> Result<Output> {
        let files = project.migrations();
        match self {
            Self::Check => Ok(Output::line(execute(project.migration_command("check"))?)),
            Self::Make(make) => Ok(Output::line(make.run(files)?)),
            Self::Graph(None, _) => Output::json(files.graph()?),
            Self::Graph(Some(id), reverse) => {
                let graph = files.graph()?;
                let nodes = graph.plan(&id.app, &id.name, reverse)?;
                Output::json(
                    serde_json::json!({"prefix":graph.prefix,"reverse":reverse,"nodes":nodes}),
                )
            }
            Self::Rollout(from) => Output::json(files.rollout_from(from)?),
            Self::Branch(destination, point) => {
                let count = match point {
                    Some(point) => files.branch_at(destination, point)?,
                    None => files.branch_to(destination, None)?,
                };
                Ok(Output::line(format!(
                    "Copied {count} migrations into {destination}"
                )))
            }
            Self::Merge(path, mode) => mode.run(files, path),
            Self::Squash(through, true) => Ok(Output::files(vec![files.squash(through)?])),
            Self::Squash(through, false) => Ok(Output::text(files.preview_squash(through)?)),
            Self::BackfillPlan(request) => Ok(Output::line(execute(
                backfill::Action::Plan.run(project, &request),
            )?)),
        }
    }
}

impl<'a> Configured<'a> {
    fn parse(args: &[&'a str]) -> Result<Self> {
        Ok(match args {
            ["constraints"] | ["constraints", "--verify"] => Self::Constraints {
                verify: args.len() == 2,
            },
            ["rollout", "--from", source, "--impact"] => Self::Impact(source.parse()?),
            ["status", "--json"] => Self::Status,
            ["baseline"] | ["baseline", "--write"] => Self::Baseline {
                write: args.len() == 2,
            },
            ["rename-grants", from, to] | ["rename-grants", from, to, "--apply"] => {
                Self::RenameGrants {
                    from,
                    to,
                    apply: args.len() == 4,
                }
            }
            [op @ ("apply" | "plan" | "revert" | "status")] => Self::Execute(op, Target::All),
            ["plan", "--reverse"] => Self::Execute("plan-reverse", Target::All),
            [op @ ("plan" | "apply"), "--squashed"] => Self::Execute(op, Target::Squashed),
            [op @ ("plan" | "revert"), "--unapply", id] => {
                let command = if *op == "plan" {
                    "plan-reverse"
                } else {
                    "revert"
                };
                Self::Execute(command, Target::App(id.parse()?))
            }
            [op @ ("plan" | "apply"), "--target", id] if id.contains('.') => {
                Self::Execute(op, Target::App(id.parse()?))
            }
            [op @ ("plan" | "apply" | "revert"), "--target", id]
            | [op @ "plan", "--reverse", "--target", id] => {
                if id.contains('.') {
                    return Err(Error::Invalid(
                        "to undo an app migration, review migrations plan --unapply app.name and use migrations revert --unapply app.name",
                    ));
                }
                let n = id
                    .parse::<usize>()
                    .ok()
                    .filter(|_| id.bytes().all(|b| b.is_ascii_digit()))
                    .ok_or(Error::Invalid("expected --target N or --target app.name"))?;
                Self::Execute(
                    if args.len() == 4 { "plan-reverse" } else { *op },
                    Target::Number(n),
                )
            }
            ["plan" | "apply" | "revert", ..] => {
                return Err(Error::Invalid(
                    "use migrations plan or apply with --target N|app.name. For rollback review migrations plan --reverse or migrations plan --unapply app.name",
                ));
            }
            ["branch" | "squash" | "rollout", ..] => {
                return Err(Error::Invalid(
                    "use migrations branch DIRECTORY [--at POINT], squash POINT [--write], or rollout --from POINT [--impact]. POINT is a number or comma-separated app names",
                ));
            }
            ["status", ..] => return Err(Error::Invalid("use migrations status [--json]")),
            _ => {
                return Err(Error::Invalid(
                    "unknown migration command or missing argument. See migrations --help",
                ));
            }
        })
    }

    async fn run(self, project: &Project) -> Result<Output> {
        match self {
            Self::Constraints { verify: true } => {
                Output::json(project.verified_constraints().await?)
            }
            Self::Constraints { verify: false } => Output::json(project.constraint_plan()?),
            Self::Impact(from) => Output::json(project.rollout_impact(from)?),
            Self::Status => Output::json(project.migration_status().await?),
            Self::Baseline { write } => {
                let reference = option("NUAGES_BASELINE_REFERENCE_URL")?
                    .as_deref()
                    .map(crate::Database::from_url)
                    .transpose()?;
                Ok(Output::line(if write {
                    project.baseline(reference.as_ref()).await?
                } else {
                    project.preview_baseline(reference.as_ref()).await?
                }))
            }
            Self::RenameGrants {
                from,
                to,
                apply: true,
            } => Output::json(project.rename_grants(from, to).await?),
            Self::RenameGrants {
                from,
                to,
                apply: false,
            } => Output::json(project.preview_grant_rename(from, to).await?),
            Self::Backfill(request, action) => {
                Ok(Output::line(action.run(project, &request).await?))
            }
            Self::Execute(command, target) => Ok(Output::line(match target {
                Target::All => project.migration_command(command).await?,
                Target::Number(n) => project.migration_to(command, n).await?,
                Target::App(id) => project.migration_app(command, &id.app, &id.name).await?,
                Target::Squashed => project.migration_squashed(command).await?,
            })),
        }
    }
}

impl<'a> Merge<'a> {
    fn parse(options: &[&'a str]) -> Result<Self> {
        Ok(match options {
            [] => Self::Preview,
            ["--write"] => Self::Write,
            ["--ordered"] => Self::Ordered,
            ["--ordered", "--write"] => Self::WriteOrdered,
            ["--ordered", "--json"] => Self::ReviewOrdered,
            ["--ordered", "--write", "--reviewed", pin] => Self::Reviewed(pin),
            ["--apps"] | ["--apps", "--json"] => Self::Apps,
            ["--apps", "--write", "--reviewed", pin] => Self::ReviewedApps(pin),
            ["--apps", ..] => {
                return Err(Error::Invalid(
                    "review migrations merge DIRECTORY --apps first. Use --apps --write --reviewed SHA256 with that fingerprint",
                ));
            }
            _ => {
                return Err(Error::Invalid(
                    "expected migrations merge DIRECTORY [--ordered] [--write]. See migrations merge --help",
                ));
            }
        })
    }

    fn run(self, files: &Migrations, source: &str) -> Result<Output> {
        Ok(match self {
            Self::Preview => Output::text(files.preview_merge(source)?),
            Self::Write => Output::files(files.merge_from(source)?.into_iter().collect()),
            Self::Ordered => Output::text(files.preview_ordered_merge(source)?),
            Self::WriteOrdered => Output::files(files.merge_ordered_from(source)?),
            Self::ReviewOrdered => {
                let review = files.review_merge(source)?;
                let output = Output::json(&review)?;
                if review.conflict.is_some() {
                    output.failed(Error::Schema("ordered merge requires manual review".into()))
                } else {
                    output
                }
            }
            Self::Reviewed(pin) => Output::files(files.merge_reviewed(source, pin)?),
            Self::Apps => Output::json(files.review_app_merge(source)?)?,
            Self::ReviewedApps(pin) => Output::files(files.merge_apps_reviewed(source, pin)?),
        })
    }
}
