//! Both the standalone app and `nuages` invoke this command dispatcher.
//! Declaration and migration-file commands never open a database connection.
use std::{env, net::SocketAddr, path::PathBuf};

use crate::{App, Application, Error, Result};

mod checks;
mod extensions;
pub use extensions::AppModule;
pub(crate) use extensions::Extensions;

const HELP: &str = "\
Run with cargo run -- <command> in the project root.

  check [--deploy] [--database] [--format human|json]
      Validate declarations offline. --database verifies installed migrations and declared indexes.
  describe | schema init <model> | schema access
  preview-delete <app.Model> <id>  Count managed references without authorizing or deleting.
  inspectdb [--json] [table ...]  Draft models or report table and column compatibility.
      Select physical table names or inspect all user tables. Review warnings on stderr.
  app [<command> [arguments]]     List or run application commands.
  collectstatic <new-directory>
      Collect registered assets for /static/ into a new project subdirectory.
  migrations check       Compare declarations with migration files without opening a database
  migrations constraints [--verify]   Report model guarantees as JSON and optionally check the database
  migrations baseline [--write]
      Verify existing tables against migration 1. Register only with --write
      Server databases need a trusted NUAGES_BASELINE_REFERENCE_URL
  migrations graph | migrations graph [--reverse] --target app.name
      Show app dependencies or one node with prerequisites or reverse dependents offline.
  migrations make [--dry-run] --app APP --name NAME [--depends app.name]... [--join]
      Record a change for one app. Use nuages for framework storage and --join to merge heads.
  migrations make [--dry-run] [--rename <app.Model> <from> <to>]...
  migrations make [--dry-run] --fill <app.Model> <field> <JSON literal> ...
      Fill a new required field on existing rows using a string, boolean or signed integer.
      The migration file records the value. Use only values safe to commit.
  migrations make [--dry-run] --nullability <app.Model> <field> required|optional
      Match the new declaration. Reconcile backfills before requiring a column.
  migrations make [--dry-run] --foreign-key <app.Model> <physical_column>
  migrations make [--dry-run] --rename-model <old.Model> <new.Model>
  migrations rename-grants <old.Model> <new.Model> [--apply]
      Inspect staff CRUD grants after a recorded rename. Stop writers before --apply.
  migrations make [--dry-run] --drop-column <app.Model> <old_field>
  migrations make [--dry-run] --drop-table <old.Model>
      Review and back up before applying an irreversible removal
  migrations make [--dry-run] --data <registered_name> <version>
      Preview the next file as JSON without writing (--dry-run), or record changes
  migrations rollout --from N|app.name[,app.name...] [--impact]
      Review the expansion window. --impact compiles for DATABASE_URL without connecting.
  migrations plan|apply --target app.name
      Install the named migration and missing prerequisites.
  migrations plan|revert --unapply app.name
      Append inverse events for the named migration and installed dependents.
  migrations status [--json]
      Inspect installed and pending migrations, squash coverage and interrupted DDL
  migrations plan [--reverse] [--target N] | apply [--target N] | revert [--target N]
      Apply through N, or undo the reversible steps after N (default one)
  migrations squash N|app.name[,app.name...] [--write]
      Review or write a replacement for empty installs. Keep the original files
  migrations plan --squashed | apply --squashed
      Use the latest reviewed prefix on a new installation
  migrations branch <new-directory> [--at N|app.name[,app.name...]]
      Copy an exact selection, prerequisites and applicable squash manifests
  migrations merge <incoming-migrations> --apps [--write --reviewed SHA256]
      Review or import app files, then join independent heads with make --join
  migrations merge <incoming-migrations> [--ordered] [--write]
  migrations merge <incoming-migrations> --ordered --json
  migrations merge <incoming-migrations> --ordered --write --reviewed SHA256
      Preview a combined file, or preserve separate model and constraint steps with --ordered
  migrations backfill plan|status <model> <from> <to>
  migrations backfill step <model> <from> <to> --plan <fingerprint> --limit <rows> [--after <id>]
  migrations backfill resume <model> <from> <to> --plan <fingerprint> --checkpoint <name> --limit <rows>
      Resume one step with a named project-local cursor. Check status before cutover.
      For two integer inputs replace <from> with --sum <left> <right> or --product <left> <right>.
      Fill only NULL destinations across all organizations, in one transaction per step.
  manage staff <user>    Enable staff status without joining a group.
  manage rights <user> <model> view,add,change,delete|none
      Replace one staff account's direct model permissions.
  manage rights <user> --manager on|off
      Delegate or revoke the permission editor for a staff account.
  manage staff <user> --group <group> --grant <permission>
      Enable staff status, add the user to the named group and grant the
      permission to the entire group. Affected users must sign in again.
  manage mfa <user>   Enroll or replace a staff authenticator in a trusted terminal
  manage verify <user> <email>
      Set a verified recovery address for an existing local account.
  jobs       Deliver ready local notifications.
  tasks backlog                      Sample the shared queue as JSON without claiming work
  tasks run | worker                 Drain ready work once or poll continuously
  tasks list [filters] | history <id>   Inspect task states. See tasks list --help
  tasks stop|replay <id> <generation>
  tasks resolve <id> <generation> delivered|not-delivered
      Resolve only after checking the provider's receipt for the task ID.
  cleanup    Remove eligible unused attachments.
  run --expanded-from N|app.name[,app.name...] --through CHECKSUM
      Verify an earlier HTTP app against a pinned nullable expansion. No automatic workers.
  run [--no-workers]    Start the HTTP server. By default, also process queued work.
      --no-workers skips automatic notifications, scheduling and task processing
      in this process. HTTP requests can still write and trigger external effects.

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

fn make_migration(migrations: &crate::data::Migrations, mut args: &[&str]) -> Result<String> {
    let mut dry_run = false;
    let mut app = None;
    let mut node = None;
    let mut dependencies = Vec::new();
    let mut join = false;
    let mut data = None;
    let mut edits = Vec::new();
    while !args.is_empty() {
        match args {
            ["--app", value, rest @ ..] if app.is_none() => {
                app = Some(*value);
                args = rest;
            }
            ["--name", value, rest @ ..] if node.is_none() => {
                node = Some(*value);
                args = rest;
            }
            ["--depends", value, rest @ ..] => {
                dependencies.push(value.parse::<crate::data::MigrationId>()?);
                args = rest;
            }
            ["--join", rest @ ..] if !join => {
                join = true;
                args = rest;
            }
            ["--dry-run", rest @ ..] if !dry_run => {
                dry_run = true;
                args = rest;
            }
            ["--data", name, version, rest @ ..] if data.is_none() && !name.starts_with('-') => {
                let version = version
                    .parse::<u32>()
                    .ok()
                    .filter(|v| *v > 0)
                    .ok_or(Error::Invalid("expected a positive data migration version"))?;
                data = Some((*name, version));
                args = rest;
            }
            ["--fill", model, field, value, rest @ ..]
                if ![model, field]
                    .iter()
                    .any(|s| s.is_empty() || s.starts_with('-')) =>
            {
                edits.push(migrations.fill(model, field, value)?);
                args = rest;
            }
            ["--fill", ..] => {
                return Err(Error::Invalid(
                    "expected --fill <app.Model> <field> <JSON literal>",
                ));
            }
            ["--nullability", model, field, direction, rest @ ..]
                if ![model, field]
                    .iter()
                    .any(|s| s.is_empty() || s.starts_with('-'))
                    && matches!(*direction, "required" | "optional") =>
            {
                edits.push(migrations.nullability(model, field, *direction == "optional")?);
                args = rest;
            }
            ["--nullability", ..] => {
                return Err(Error::Invalid(
                    "expected --nullability <app.Model> <field> required|optional",
                ));
            }
            ["--drop-column", model, field, rest @ ..]
                if ![model, field]
                    .iter()
                    .any(|s| s.is_empty() || s.starts_with('-')) =>
            {
                edits.push(migrations.drop_column(model, field)?);
                args = rest;
            }
            ["--drop-table", model, rest @ ..] if !model.is_empty() && !model.starts_with('-') => {
                edits.push(crate::data::Upgrade::drop_table(model));
                args = rest;
            }
            ["--foreign-key", model, column, rest @ ..]
                if ![model, column]
                    .iter()
                    .any(|name| name.is_empty() || name.starts_with('-')) =>
            {
                edits.push(migrations.foreign_key(model, column)?);
                args = rest;
            }
            ["--rename-model", from, to, rest @ ..]
                if ![from, to]
                    .iter()
                    .any(|s| s.is_empty() || s.starts_with('-')) =>
            {
                edits.push(migrations.rename_model(from, to)?);
                args = rest;
            }
            ["--rename", model, from, to, rest @ ..]
                if ![model, from, to]
                    .iter()
                    .any(|name| name.is_empty() || name.starts_with('-')) =>
            {
                edits.push(migrations.rename(model, from, to)?);
                args = rest;
            }
            _ => {
                return Err(Error::Invalid(
                    "expected migrations make [--dry-run] [--rename <app.Model> <from> <to> ... | --fill <app.Model> <field> <JSON literal> | --nullability <app.Model> <field> required|optional | --foreign-key <app.Model> <physical_column> | --rename-model <old.Model> <new.Model> | --drop-column <app.Model> <old_field> | --drop-table <old.Model> | --data <name> <version>]",
                ));
            }
        }
    }
    if data.is_some() && !edits.is_empty() {
        return Err(Error::Invalid(
            "record data changes separately from schema changes",
        ));
    }
    if app.is_some() || node.is_some() || join || !dependencies.is_empty() {
        let (Some(app), Some(name)) = (app, node) else {
            return Err(Error::Invalid(
                "expected --app APP --name NAME for app migrations",
            ));
        };
        let mut spec = crate::data::AppMigration::new(app, name);
        for dependency in dependencies {
            spec = spec.depends_on(&dependency.app, &dependency.name);
        }
        for edit in edits {
            spec = spec.upgrade(edit);
        }
        if let Some((name, version)) = data {
            spec = spec.data(name, version);
        }
        if join {
            spec = spec.join();
        }
        if dry_run {
            return Ok(serde_json::to_string_pretty(
                &migrations.preview_app(&spec)?,
            )?);
        }
        return Ok(match migrations.make_app(&spec)? {
            Some(path) => format!("Created {}", path.display()),
            None => "No storage changes.".into(),
        });
    }
    if dry_run {
        let preview = match data {
            Some((name, version)) => migrations.preview_data(name, version)?,
            None => migrations.preview_with(&edits)?,
        };
        return Ok(serde_json::to_string_pretty(&preview)?);
    }
    let created = match data {
        Some((name, version)) => migrations.make_data(name, version)?,
        None => migrations.make_with(&edits)?,
    };
    Ok(match created {
        Some(file) => format!("Created {}", file.display()),
        None => "No storage changes.".into(),
    })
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

// The CLI prints no connection details or copied values. A cursor is
// exclusive and never implies that earlier keys have been reconciled.
fn backfill_request<'a>(
    model: &str,
    fields: &'a [&'a str],
) -> Result<(crate::Backfill, &'a [&'a str])> {
    use crate::Backfill;
    let (request, options) = match fields {
        ["--sum", left, right, to, rest @ ..] => {
            (Backfill::named_sum(model, left, right, to), rest)
        }
        ["--product", left, right, to, rest @ ..] => {
            (Backfill::named_product(model, left, right, to), rest)
        }
        [from, to, rest @ ..] if !from.starts_with('-') => (Backfill::named(model, from, to), rest),
        _ => {
            return Err(Error::Invalid(
                "expected backfill source and destination fields",
            ));
        }
    };
    Ok((request, options))
}

fn backfill_progress(output: &mut serde_json::Value, status: crate::BackfillProgress) {
    output["total"] = status.total.into();
    output["matched"] = status.matched.into();
    output["pending"] = status.pending.into();
    output["mismatched"] = status.mismatched.into();
    output["first_mismatch"] = serde_json::json!(status.first_mismatch);
    output["complete"] = status.is_complete().into();
}

async fn backfill(
    project: &crate::Project,
    request: &crate::Backfill,
    op: &str,
    args: &[&str],
) -> Result<serde_json::Value> {
    use serde_json::json;
    let plan = project.backfill(request)?;
    let mut output =
        json!({"plan":plan.fingerprint(),"version":plan.version(),"migration":plan.migration_id()});
    match (op, args) {
        ("plan", []) => {}
        ("status", []) => {
            backfill_progress(&mut output, project.backfill_progress(&plan).await?);
        }
        ("step" | "resume", ["--plan", expected, options @ ..]) => {
            if *expected != plan.fingerprint() {
                return Err(Error::Schema(
                    "backfill plan changed. Review the new plan before continuing".into(),
                ));
            }
            let limit = |n: &str| {
                n.parse::<u32>()
                    .map_err(|_| Error::Invalid("backfill limit"))
            };
            let step = match (op, options) {
                ("step", ["--limit", n]) => project.backfill_step(&plan, None, limit(n)?).await?,
                ("step", ["--limit", n, "--after", key]) => {
                    project
                        .backfill_step(&plan, Some(key.parse()?), limit(n)?)
                        .await?
                }
                (
                    "resume",
                    ["--checkpoint", name, "--limit", n] | ["--limit", n, "--checkpoint", name],
                ) => {
                    let resumed = project.backfill_resume(&plan, name, limit(n)?).await?;
                    output["checkpoint"] = json!(name);
                    output["pass"] = resumed.pass.into();
                    output["complete"] = resumed.is_complete().into();
                    if let Some(status) = resumed.progress {
                        backfill_progress(&mut output, status);
                    }
                    resumed.step
                }
                _ => {
                    return Err(Error::Invalid(
                        "expected --limit <rows>, with --checkpoint <name> for resume or optional --after <id> for step",
                    ));
                }
            };
            output["scanned"] = step.scanned.into();
            output["filled"] = step.filled.into();
            output["next"] = json!(step.next);
        }
        _ => {
            return Err(Error::Invalid(
                "expected backfill plan, status, step or resume with --plan and --limit",
            ));
        }
    }
    Ok(output)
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
    match args.as_slice() {
        ["tasks", "list", "--help" | "-h"] => {
            println!("{}", crate::tasks::LIST_HELP);
            return Ok(());
        }
        // Check scope even in a standalone app, before reading DATABASE_URL.
        // The old positional form could change grants for unrelated accounts.
        ["manage", "staff", .., "--help" | "-h"] => {
            println!("{HELP}");
            return Ok(());
        }
        ["manage", "staff", _] | ["manage", "staff", _, "--group", _, "--grant", _] => {
            return operator(with_database(app)?, &args, None);
        }
        ["manage", "staff", ..] => {
            return Err(Error::Invalid(
                "use manage staff <user> for staff status, manage rights for personal model grants, or manage staff <user> --group <group> --grant <permission> for the entire group",
            ));
        }
        ["app", values @ ..] => return extensions::run(app, values),
        [name, ..] if app.registry.extensions.contains(name) => {
            return extensions::run(app, &args);
        }
        _ => {}
    }
    // Only commands that interact with the live app read a database URL.
    // Declarations, schema init and migration files need no credentials.
    let app = if matches!(
        args.as_slice(),
        ["migrations", "apply" | "plan" | "revert" | "status"]
            | ["migrations", "status", "--json"]
            | ["migrations", "baseline"]
            | ["migrations", "baseline", "--write"]
            | ["migrations", "plan", "--reverse"]
            | ["migrations", "plan" | "apply", "--squashed"]
            | ["migrations", "plan" | "apply" | "revert", "--target", _]
            | ["migrations", "plan" | "revert", "--unapply", _]
            | ["migrations", "plan", "--reverse", "--target", _]
            | ["migrations", "backfill", "status" | "step" | "resume", ..]
            | ["migrations", "rename-grants", _, _]
            | ["migrations", "rename-grants", _, _, "--apply"]
            | ["manage", ..]
            | ["tasks", ..]
            | ["jobs" | "cleanup"]
    ) {
        with_database(app)?
    } else {
        app
    };
    match args.as_slice() {
        ["-h" | "--help" | "help"]
        | [_, "--help" | "-h"]
        | [
            "migrations",
            "make" | "graph" | "rename-grants",
            "--help" | "-h",
        ] => {
            println!("{HELP}");
            app.registry.extensions.help();
        }
        ["-V" | "--version"] => println!("nuages {}", env!("CARGO_PKG_VERSION")),
        ["check", options @ ..] => return checks::run(app, options),
        ["describe"] => {
            let app = configured_app(app)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&app.project(".")?.describe())?
            );
        }
        ["schema", "init", model] => println!("{}", app.project(".")?.schema(model)?),
        ["schema", "access"] => {
            let project = app.project(".")?;
            println!("{}", serde_json::to_string_pretty(&project.access_plan())?);
        }
        ["migrations", "rollout", "--from", from]
        | ["migrations", "rollout", "--from", from, "--impact"] => {
            let from = from.parse::<crate::data::MigrationPoint>()?;
            let plan = if args.len() == 5 {
                with_database(app)?.project(".")?.rollout_impact(from)?
            } else {
                app.project(".")?.migrations().rollout_from(from)?
            };
            println!("{}", serde_json::to_string_pretty(&plan)?);
        }
        ["migrations", "constraints"] | ["migrations", "constraints", "--verify"] => {
            let project = with_database(app)?.project(".")?;
            let verify = args.len() == 3;
            return execute(async {
                let plan = if verify {
                    project.verified_constraints().await?
                } else {
                    project.constraint_plan()?
                };
                println!("{}", serde_json::to_string_pretty(&plan)?);
                Ok(())
            });
        }
        ["preview-delete", model, id] => {
            let key = id.parse::<crate::ObjectId>()?;
            let project = with_database(app)?.project(".")?;
            return execute(async {
                let preview = project.preview_delete(model, key).await?;
                println!("{}", serde_json::to_string_pretty(&preview)?);
                Ok(())
            });
        }
        ["inspectdb", tables @ ..] => {
            let project = with_database(app)?.project(".")?;
            return execute(async {
                if let ["--json", selected @ ..] = tables {
                    let report = project.inspect_db_report(selected).await?;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                    return Ok(());
                }
                let draft = project.inspect_db(tables).await?;
                for warning in draft.warnings {
                    eprintln!("Warning: {warning}");
                }
                if draft.source.is_empty() {
                    return Err(Error::Schema("no supported user tables to draft".into()));
                }
                print!("{}", draft.source);
                Ok(())
            });
        }
        ["collectstatic", directory] => {
            let files = app.project(".")?.collect_static(directory)?;
            println!("Collected {files} public files. Mount {directory} at /static/.");
        }
        ["migrations", "branch", destination]
        | ["migrations", "branch", destination, "--at", _]
            if !destination.starts_with('-') =>
        {
            let project = app.project(".")?;
            let files = project.migrations();
            let count = match args.get(4) {
                Some(point) => {
                    files.branch_at(destination, point.parse::<crate::data::MigrationPoint>()?)?
                }
                None => files.branch_to(destination, None)?,
            };
            println!("Copied {count} migrations into {destination}");
        }
        ["migrations", "merge", source, "--apps"]
        | ["migrations", "merge", source, "--apps", "--json"]
            if !source.starts_with('-') =>
        {
            let review = app.project(".")?.migrations().review_app_merge(source)?;
            println!("{}", serde_json::to_string_pretty(&review)?);
        }
        ["migrations", "merge", source, "--ordered", "--json"] if !source.starts_with('-') => {
            let review = app.project(".")?.migrations().review_merge(source)?;
            println!("{}", serde_json::to_string_pretty(&review)?);
            if review.conflict.is_some() {
                return Err(Error::Schema("ordered merge requires manual review".into()));
            }
        }
        [
            "migrations",
            "merge",
            source,
            mode @ ("--ordered" | "--apps"),
            "--write",
            "--reviewed",
            fingerprint,
        ] if !source.starts_with('-') => {
            let project = app.project(".")?;
            let migrations = project.migrations();
            let files = if *mode == "--apps" {
                migrations.merge_apps_reviewed(source, fingerprint)?
            } else {
                migrations.merge_reviewed(source, fingerprint)?
            };
            if files.is_empty() {
                println!("No missing changes.");
            }
            for file in files {
                println!("Created {}", file.display());
            }
        }
        ["migrations", "merge", source, "--ordered"]
        | ["migrations", "merge", source, "--ordered", "--write"]
            if !source.starts_with('-') =>
        {
            let project = app.project(".")?;
            let migrations = project.migrations();
            if args.len() == 4 {
                print!("{}", migrations.preview_ordered_merge(source)?);
            } else {
                let files = migrations.merge_ordered_from(source)?;
                if files.is_empty() {
                    println!("No missing changes.");
                }
                for file in files {
                    println!("Created {}", file.display());
                }
            }
        }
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
        ["migrations", "squash", id] | ["migrations", "squash", id, "--write"] => {
            let through = id.parse::<crate::data::MigrationPoint>()?;
            let project = app.project(".")?;
            if args.len() == 3 {
                print!("{}", project.migrations().preview_squash(through)?);
            } else {
                println!(
                    "Created {}",
                    project.migrations().squash(through)?.display()
                );
            }
        }
        ["migrations", "plan" | "apply", "--squashed"] => {
            let project = app.project(".")?;
            return execute(async {
                println!("{}", project.migration_squashed(args[1]).await?);
                Ok(())
            });
        }
        ["migrations", "rename-grants", from, to]
        | ["migrations", "rename-grants", from, to, "--apply"] => {
            let project = app.project(".")?;
            let apply = args.len() == 5;
            return execute(async {
                let report = if apply {
                    project.rename_grants(from, to).await?
                } else {
                    project.preview_grant_rename(from, to).await?
                };
                println!("{}", serde_json::to_string_pretty(&report)?);
                Ok(())
            });
        }
        ["migrations", "backfill", operation, model, fields @ ..] => {
            let (request, options) = backfill_request(model, fields)?;
            let project = app.project(".")?;
            return execute(async {
                println!(
                    "{}",
                    backfill(&project, &request, operation, options).await?
                );
                Ok(())
            });
        }
        ["migrations", "baseline"] | ["migrations", "baseline", "--write"] => {
            let reference = option("NUAGES_BASELINE_REFERENCE_URL")?
                .as_deref()
                .map(crate::Database::from_url)
                .transpose()?;
            let project = app.project(".")?;
            return execute(async {
                let report = if args.len() == 2 {
                    project.preview_baseline(reference.as_ref()).await?
                } else {
                    project.baseline(reference.as_ref()).await?
                };
                println!("{report}");
                Ok(())
            });
        }
        ["migrations", "status", "--json"] => {
            let project = app.project(".")?;
            return execute(async {
                let report = project.migration_status().await?;
                println!("{}", serde_json::to_string_pretty(&report)?);
                Ok(())
            });
        }
        ["migrations", "graph"] => {
            println!(
                "{}",
                serde_json::to_string_pretty(&app.project(".")?.migrations().graph()?)?
            );
        }
        ["migrations", "graph", "--target", id]
        | ["migrations", "graph", "--reverse", "--target", id] => {
            let id = id.parse::<crate::data::MigrationId>()?;
            let graph = app.project(".")?.migrations().graph()?;
            let reverse = args.len() == 5;
            let plan = graph.plan(&id.app, &id.name, reverse)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "prefix": graph.prefix, "reverse": reverse, "nodes": plan
                }))?
            );
        }
        ["migrations", "make", options @ ..] => {
            let project = app.project(".")?;
            println!("{}", make_migration(project.migrations(), options)?);
        }
        ["migrations", "plan" | "apply", "--target", id]
        | ["migrations", "plan" | "revert", "--unapply", id]
            if id.contains('.') || args[2] == "--unapply" =>
        {
            let target = id.parse::<crate::data::MigrationId>()?;
            let command = if args[1] == "plan" && args[2] == "--unapply" {
                "plan-reverse"
            } else {
                args[1]
            };
            let project = app.project(".")?;
            return execute(async {
                println!(
                    "{}",
                    project
                        .migration_app(command, &target.app, &target.name)
                        .await?
                );
                Ok(())
            });
        }
        ["migrations", "plan" | "apply" | "revert", "--target", id]
        | ["migrations", "plan", "--reverse", "--target", id] => {
            let command = if args.len() == 5 {
                "plan-reverse"
            } else {
                args[1]
            };
            if !id.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Error::Invalid("migration target"));
            }
            let target = id
                .parse::<usize>()
                .map_err(|_| Error::Invalid("migration target"))?;
            let project = app.project(".")?;
            return execute(async {
                println!("{}", project.migration_to(command, target).await?);
                Ok(())
            });
        }
        ["migrations", "plan", "--reverse"]
        | [
            "migrations",
            "check" | "plan" | "apply" | "revert" | "status",
        ] => {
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
        [] | ["run"] | ["run", "--no-workers"] | ["run", "--expanded-from", _, "--through", _] => {
            let addr = bind_address()?;
            let app = configured_app(with_database(app)?)?.for_cli(PathBuf::from(".local/mail"));
            let no_workers = args.ends_with(&["--no-workers"]);
            operator_log();
            return execute(async {
                // Bind once so :0 gets the same port in the trusted origin,
                // generated links and the actual listening socket.
                let listener = tokio::net::TcpListener::bind(addr).await?;
                let project = app.listener_origin(listener.local_addr()?).project(".")?;
                let server = match args.as_slice() {
                    ["run", "--expanded-from", from, "--through", tip] => {
                        let from = from.parse::<crate::data::MigrationPoint>()?;
                        project.start_during_expansion(from, tip).await?
                    }
                    _ if no_workers => project.start().await?.without_workers(),
                    _ => project.start().await?,
                };
                server.serve_on(listener).await
            });
        }
        ["manage", "rights", _, _, _]
        | ["manage", "verify", _, _]
        | ["manage", "mfa", _]
        | ["jobs" | "cleanup"]
        | ["tasks", ..] => return operator(app, &args, None),
        _ => {
            return Err(Error::Invalid(
                "unknown command or missing argument. See --help",
            ));
        }
    }
    Ok(())
}

fn operator(app: App, args: &[&str], custom: Option<extensions::Handler>) -> Result<()> {
    let app = if custom.is_some() || args.first() == Some(&"tasks") {
        configured_app(app)?
    } else {
        app
    };
    operator_log();
    execute(async {
        let project = app.for_cli(PathBuf::from(".local/mail")).project(".")?;
        let application = project.start().await?;
        let result = match custom {
            Some(run) => application.scope(run(&application, args)).await,
            None if args == ["tasks", "worker"] => {
                return application
                    .worker_with_shutdown(crate::app::shutdown())
                    .await;
            }
            None => manage(&application, args).await,
        };
        application.close().await;
        result
    })
    .inspect_err(crate::operations::log::management_failure)
}

async fn manage(application: &Application, args: &[&str]) -> Result<()> {
    match args {
        #[cfg(feature = "mfa")]
        ["manage", "mfa", username] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            let pending = auth.begin_staff_mfa(actor.id).await?;
            println!(
                "Private. Add this account in your authenticator and enter the current code.\n{}",
                pending.provisioning_uri()?
            );
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            let codes = auth.confirm_staff_mfa(pending, input.trim()).await?;
            println!(
                "Previous sessions revoked. Keep the following single-use recovery codes offline."
            );
            for code in codes.codes() {
                println!("{code}");
            }
        }
        #[cfg(not(feature = "mfa"))]
        ["manage", "mfa", _] => {
            return Err(Error::Schema(
                "enable the mfa feature and configure staff_mfa first".into(),
            ));
        }
        ["manage", "staff", username] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            auth.set_staff(actor.id, true).await?;
            println!("Staff status enabled. Group memberships unchanged.");
        }
        ["manage", "rights", username, model, value] => {
            application.manage_rights(username, model, value).await?;
            println!("Staff permissions saved. Group grants unchanged.");
        }
        [
            "manage",
            "staff",
            username,
            "--group",
            group,
            "--grant",
            permission,
        ] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            auth.provision_staff(actor.id, group, permission).await?;
            println!("Staff status enabled. Permission granted to the entire named group.");
        }
        ["manage", "verify", username, email] => {
            let auth = application.auth()?;
            let actor = auth.find_user(username).await?;
            auth.set_verified_email(actor.id, email).await?;
            println!("Recovery address verified.");
        }
        ["tasks", options @ ..] => application.tasks().manage(options).await?,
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

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::prelude::*;

    #[test]
    fn install_modules_in_dependency_order_and_report_missing_or_cyclic_edges() -> Result<()> {
        use std::{cell::RefCell, rc::Rc};
        let log = Rc::new(RefCell::new(Vec::new()));
        let module = |name| {
            let log = log.clone();
            AppModule::new(name, move |app| {
                log.borrow_mut().push(name);
                app
            })
        };
        let base = || App::new("Office").module("accounts", |app| app);
        let root = tempfile::tempdir()?;
        base()
            .modules([
                module("reports").requires("desk").requires("accounts"),
                module("sales"),
                module("desk").requires("accounts"),
            ])
            .project(root.path())?;
        assert_eq!(*log.borrow(), ["sales", "desk", "reports"]);
        for (modules, message) in [
            (
                vec![module("early"), module("reports").requires("desk")],
                "requires missing module desk",
            ),
            (
                vec![
                    module("early"),
                    module("a").requires("b"),
                    module("b").requires("a"),
                ],
                "a -> b -> a",
            ),
            (vec![module("accounts")], "duplicate"),
            (vec![module("early"), module("early")], "duplicate"),
        ] {
            let failure = base().modules(modules).project(root.path());
            assert!(matches!(failure, Err(Error::Schema(s)) if s.contains(message)));
        }
        assert_eq!(log.borrow().len(), 3);
        Ok(())
    }

    #[test]
    fn cli_app_migration_preview_and_publication_share_prerequisites() -> Result<()> {
        #[derive(Model)]
        #[model(name = "desk.Notice", table = "desk_notice")]
        struct Notice {
            id: Key<Self>,
            title: String,
        }
        let root = tempfile::tempdir()?;
        let files = Migrations::new(root.path())
            .module("receipts", "CREATE TABLE receipts (id INTEGER PRIMARY KEY)")
            .model::<Notice>();
        let framework = ["--name", "storage", "--app", "nuages"];
        for invalid in [
            &["--app", "desk"][..],
            &["--name", "initial"],
            &["--join"],
            &["--depends", "nuages.storage"],
            &["--app", "../desk", "--name", "initial"],
        ] {
            assert!(make_migration(&files, invalid).is_err());
        }
        make_migration(&files, &framework)?;
        let options = [
            "--app",
            "desk",
            "--name",
            "initial",
            "--depends",
            "nuages.storage",
            "--dry-run",
        ];
        let preview = make_migration(&files, &options)?;
        assert!(!root.path().join("apps/desk").exists());
        make_migration(&files, &options[..6])?;
        files.check_history()?;
        let graph = files.graph()?;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&preview)?,
            serde_json::to_value(&graph.nodes[1])?
        );
        assert_eq!(graph.nodes[1].dependencies, [graph.nodes[0].id.clone()]);
        Ok(())
    }

    #[test]
    fn cli_nullability_confirms_the_new_declaration_before_writing() -> Result<()> {
        #[derive(Model)]
        #[model(name = "library.Quote", table = "price_quote")]
        struct Bridge {
            id: Key<Self>,
            #[column(native)]
            price: Option<Decimal<18, 4>>,
        }
        #[derive(Model)]
        #[model(name = "library.Quote", table = "price_quote")]
        struct Contract {
            id: Key<Self>,
            #[column(native)]
            price: Decimal<18, 4>,
        }
        let root = tempfile::tempdir()?;
        let bridge = Migrations::new(root.path()).model::<Bridge>();
        let contract = Migrations::new(root.path()).model::<Contract>();
        bridge.make()?;
        let apply = ["--nullability", Contract::NAME, "price", "required"];
        for invalid in [
            &[][..],
            &apply[..3],
            &["--nullability", "Quote", "price", "required"],
            &["--nullability", Contract::NAME, "unknown", "required"],
            &["--nullability", Contract::NAME, "price", "optional"],
            &["--nullability", Contract::NAME, "price", "yes"],
        ] {
            assert!(make_migration(&contract, invalid).is_err());
        }
        let preview = make_migration(
            &contract,
            &[
                "--dry-run",
                "--nullability",
                Contract::NAME,
                "price",
                "required",
            ],
        )?;
        let expected = contract
            .preview_with(&[Upgrade::nullability::<Contract>("price")])?
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&preview)?,
            serde_json::to_value(expected)?
        );
        assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
        make_migration(&contract, &apply)?;
        contract.check_history()?;
        make_migration(
            &bridge,
            &["--nullability", Bridge::NAME, "price", "optional"],
        )?;
        bridge.check_history()
    }

    #[test]
    fn removal_cli_requires_an_exact_single_confirmation() -> Result<()> {
        #[derive(Model)]
        #[model(name = "example.Venue", table = "legacy_venue")]
        struct Venue {
            id: Key<Self>,
            address: String,
        }
        #[derive(Model)]
        #[model(name = "example.Venue", table = "legacy_venue")]
        struct Shorter {
            id: Key<Self>,
        }
        let dir = tempfile::tempdir()?;
        let empty = Migrations::new(dir.path());
        empty.clone().model::<Venue>().make()?.unwrap();
        let current = empty.clone().model::<Shorter>();
        let remove = ["--drop-column", "example.Venue", "address"];
        assert!(make_migration(&current, &[]).is_err());
        assert!(make_migration(&current, &["--drop-column", "Venue", "address"]).is_err());
        assert!(make_migration(&current, &["--drop-table", "example.Venue"]).is_err());
        let preview: serde_json::Value = serde_json::from_str(&make_migration(
            &current,
            &["--dry-run", "--drop-column", "example.Venue", "address"],
        )?)?;
        assert_eq!(preview["reversible"], false);
        assert_eq!(preview["changes"][0]["op"], "drop_column");
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        make_migration(&current, &remove)?;
        assert!(make_migration(&empty, &["--drop-table", "legacy_venue"]).is_err());
        make_migration(&empty, &["--drop-table", "example.Venue"])?;
        empty.check_history()?;
        Ok(())
    }

    #[test]
    fn fill_cli_shares_typed_history_and_keeps_literals_out_of_diagnostics() -> Result<()> {
        #[derive(Model)]
        #[model(name = "store.Item", table = "store_item")]
        struct Before {
            id: Key<Self>,
            code: String,
        }
        #[derive(Model)]
        #[model(name = "store.Item", table = "store_item")]
        struct After {
            id: Key<Self>,
            code: String,
            #[column(max_len = 32, default = "future-default")]
            label: String,
            #[column(min = -10, default = 42)]
            quantity: i64,
            #[column(default = false)]
            checked: bool,
        }
        let root = tempfile::tempdir()?;
        let old = Migrations::new(root.path()).model::<Before>();
        let original = old.make()?.unwrap();
        let before = std::fs::read(&original)?;
        let next = Migrations::new(root.path()).model::<After>();
        let model = After::NAME;
        let literal = r#""기존 \"상품\"""#;
        let marker = "기존";
        let failure = |args: &[&str]| {
            let error = make_migration(&next, args).unwrap_err().to_string();
            assert!(!error.contains(marker) && !error.contains("future-default"));
            error
        };
        assert!(failure(&[]).contains("--fill store.Item label"));
        assert!(failure(&["--fill", "Item", "label", literal]).contains("unregistered model Item"));
        assert!(failure(&["--fill", model, "labelled", literal]).contains("store.Item.labelled"));
        assert!(
            failure(&["--fill", model, "label", literal]).contains("--fill store.Item quantity")
        );
        for invalid in [
            &["--fill", model, "label"][..],
            &["--fill", model, "label", "--dry-run"],
            &["--fill", model, "code", literal],
            &["--fill", model, "checked", literal],
            &["--fill", model, "label", r#""기존\u0000""#],
            &[
                "--fill",
                model,
                "label",
                r#""기존123456789012345678901234567890123""#,
            ],
            &[
                "--fill", model, "label", literal, "--fill", model, "label", literal,
            ],
            &[
                "--fill",
                model,
                "label",
                literal,
                "--data",
                "app.prepare",
                "1",
            ],
        ] {
            failure(invalid);
        }
        for invalid in [
            "기존",
            "null",
            "[]",
            "{}",
            "1.5",
            "1e2",
            "-11",
            "9223372036854775808",
            "-9223372036854775809",
            r#"{"$serde_json::private::Number":"7"}"#,
        ] {
            let error = failure(&["--fill", model, "quantity", invalid]);
            assert!(error.contains("store.Item.quantity"));
            assert!(!error.contains(invalid), "{error}");
        }
        let args = [
            "--fill",
            model,
            "label",
            literal,
            "--fill",
            model,
            "quantity",
            "-6",
            "--fill",
            model,
            "checked",
            "true",
            "--dry-run",
        ];
        let typed = [
            Upgrade::fill::<After>("label", "기존 \"상품\""),
            Upgrade::fill_integer::<After>("quantity", -6),
            Upgrade::fill_bool::<After>("checked", true),
        ];
        let preview = make_migration(&next, &args)?;
        assert_eq!(
            preview,
            serde_json::to_string_pretty(&next.preview_with(&typed)?)?
        );
        assert!(
            !preview.contains(marker)
                && !preview.contains("future-default")
                && !preview.contains("-6")
        );
        assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
        assert_eq!(std::fs::read(&original)?, before);

        let reference = tempfile::tempdir()?;
        Migrations::new(reference.path()).model::<Before>().make()?;
        let expected = Migrations::new(reference.path())
            .model::<After>()
            .make_with(&typed)?
            .unwrap();
        let write = &args[..args.len() - 1];
        make_migration(&next, write)?;
        next.check_history()?;
        failure(write);
        assert_eq!(std::fs::read(&original)?, before);
        assert_eq!(
            std::fs::read(root.path().join("000002.json"))?,
            std::fs::read(expected)?
        );
        assert_eq!(std::fs::read_dir(root.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn foreign_key_cli_previews_and_records_only_the_requested_retarget() -> Result<()> {
        #[derive(Model)]
        #[model(name = "example.Venue", table = "old_venue")]
        struct Venue {
            id: Key<Self>,
        }
        #[derive(Model)]
        #[model(name = "example.Hall", table = "new_hall")]
        struct Hall {
            id: Key<Self>,
        }
        #[derive(Model)]
        #[model(name = "example.Event", table = "event_record", index(venue))]
        struct Before {
            id: Key<Self>,
            #[column(on_delete=Restrict)]
            venue: Ref<Venue>,
        }
        #[derive(Model)]
        #[model(name = "example.Event", table = "event_record", index(venue))]
        struct After {
            id: Key<Self>,
            #[column(on_delete=Restrict)]
            venue: Ref<Hall>,
        }
        let dir = tempfile::tempdir()?;
        let models = || Migrations::new(dir.path()).model::<Venue>().model::<Hall>();
        let initial = models().model::<Before>().make()?.unwrap();
        let bytes = std::fs::read(&initial)?;
        let after = models().model::<After>();
        let edit = ["--foreign-key", After::NAME, "venue_id"];
        for invalid in [
            &edit[..2],
            &["--foreign-key", "Event", "venue_id"],
            &["--foreign-key", After::NAME, "venue"],
            &["--foreign-key", After::NAME, "--dry-run"],
            &[
                "--foreign-key",
                After::NAME,
                "venue_id",
                "--foreign-key",
                After::NAME,
                "venue_id",
            ],
        ] {
            assert!(make_migration(&after, invalid).is_err());
        }
        let preview: serde_json::Value = serde_json::from_str(&make_migration(
            &after,
            &["--dry-run", "--foreign-key", After::NAME, "venue_id"],
        )?)?;
        assert_eq!(
            preview,
            serde_json::json!({
                "id": 2,
                "version": 3,
                "reversible": false,
                "changes": [{
                    "op":"retarget_foreign_key", "model":After::NAME, "column":"venue_id",
                    "from":"old_venue", "to":"new_hall"
                }]
            })
        );
        assert!(!dir.path().join("000002.json").exists());
        make_migration(&after, &edit)?;
        after.check_history()?;
        assert_eq!(std::fs::read(&initial)?, bytes);
        Ok(())
    }

    #[test]
    fn author_data_file_without_running_the_application_callback() -> Result<()> {
        #[derive(Model)]
        #[model(name = "test.Entry", table = "cli_entry")]
        struct Entry {
            id: Key<Self>,
        }
        let migration = DataMigration::new("test.backfill", 1, &["test.Entry"], |_| {
            Box::pin(async { Err(Error::Storage) })
        });
        let dir = tempfile::tempdir()?;
        let project = App::new("Records")
            .model::<Entry>()
            .data_migration(migration)
            .project(dir.path())?;
        let m = project.migrations();
        m.make()?;
        for args in [
            &["--data", "test.backfill"][..],
            &["--data", "test.backfill", "0"],
            &[
                "--data",
                "test.backfill",
                "1",
                "--rename",
                "test.Entry",
                "a",
                "b",
            ],
            &["--data", "unknown", "1"],
        ] {
            assert!(make_migration(m, args).is_err());
        }
        let args = ["--data", "test.backfill", "1", "--dry-run"];
        let preview: serde_json::Value = serde_json::from_str(&make_migration(m, &args)?)?;
        assert_eq!(preview["changes"][0]["op"], "data");
        assert_eq!(
            preview["changes"][0]["models"],
            serde_json::json!(["test.Entry"])
        );
        assert!(!dir.path().join("migrations/000002.json").exists());
        make_migration(m, &args[..3])?;
        assert_eq!(make_migration(m, &args)?, "null");
        m.check_history()
    }

    #[test]
    fn model_rename_cli_previews_the_logical_and_physical_mapping() -> Result<()> {
        #[derive(Model)]
        #[model(name = "catalog.Item", table = "catalog_item")]
        struct Item {
            id: Key<Self>,
        }

        #[derive(Model)]
        #[model(name = "catalog.Product", table = "products")]
        struct Product {
            id: Key<Self>,
        }

        let path = tempfile::tempdir()?;
        crate::data::Migrations::new(path.path())
            .model::<Item>()
            .make()?;
        let current = crate::data::Migrations::new(path.path()).model::<Product>();
        let args = [
            "--rename-model",
            "catalog.Item",
            "catalog.Product",
            "--dry-run",
        ];
        let preview: serde_json::Value = serde_json::from_str(&make_migration(&current, &args)?)?;
        assert_eq!(
            preview["changes"][0],
            serde_json::json!({
                "op": "rename_model", "from": "catalog.Item", "to": "catalog.Product",
                "from_table": "catalog_item", "to_table": "products"
            })
        );
        assert!(make_migration(&current, &args[..2]).is_err());
        assert!(
            make_migration(
                &current,
                &["--rename-model", "catalog.Item", "catalog.Wrong"]
            )
            .is_err()
        );
        assert!(!path.path().join("000002.json").exists());
        make_migration(&current, &args[..3])?;
        current.check_history()?;
        Ok(())
    }

    #[test]
    fn a_backfill_operator_is_part_of_the_reviewed_request() -> Result<()> {
        let model = "example.Line";
        for (op, expected) in [
            (
                "--product",
                Backfill::named_product(model, "price", "units", "total"),
            ),
            (
                "--sum",
                Backfill::named_sum(model, "price", "units", "total"),
            ),
        ] {
            let args = [
                op, "price", "units", "total", "--plan", "hash", "--limit", "7",
            ];
            let (request, options) = backfill_request(model, &args)?;
            assert_eq!(request, expected);
            assert_eq!(options, &args[4..]);
            assert!(backfill_request(model, &args[..3]).is_err());
        }
        assert!(backfill_request(model, &["--sql", "price", "units", "total"]).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn backfill_cli_checks_the_reviewed_plan_and_continuation() -> Result<()> {
        #[derive(Model)]
        #[model(name = "example.Receipt", table = "example_receipt")]
        struct Receipt {
            id: UuidKey<Self>,
            cents: i64,
            archived: Option<String>,
        }
        let dir = tempfile::tempdir()?;
        let p = App::new("receipts")
            .model::<Receipt>()
            .project(dir.path())?;
        p.migrations().make()?;
        let (task, rest) = backfill_request(Receipt::NAME, &["cents", "archived"])?;
        assert!(rest.is_empty());
        let preview = backfill(&p, &task, "plan", &[]).await?;
        assert!(!p.database_path().unwrap().exists());
        let hash = preview["plan"].as_str().unwrap();
        p.migration_command("apply").await?;
        let app = p.start().await?;
        let mut tx = app.transaction().await?;
        tx.insert_many(vec![
            vec![Receipt::CENTS.set(5)],
            vec![Receipt::CENTS.set(-73)],
        ])
        .await?;
        tx.commit().await?;
        app.close().await;
        for args in [
            vec!["--plan", "stale", "--limit", "1"],
            vec!["--plan", hash, "--limit", "0"],
            vec!["--plan", hash, "--limit", "2", "--after", "1"],
        ] {
            assert!(backfill(&p, &task, "step", &args).await.is_err());
        }
        assert_eq!(backfill(&p, &task, "status", &[]).await?["pending"], 2);
        let first = backfill(&p, &task, "step", &["--plan", hash, "--limit", "1"]).await?;
        assert_eq!(first["filled"], 1);
        let cursor = first["next"].as_str().unwrap();
        let second = backfill(
            &p,
            &task,
            "step",
            &["--plan", hash, "--limit", "2", "--after", cursor],
        )
        .await?;
        assert_eq!(second["filled"], 1);
        assert!(second["next"].is_null());
        let state = backfill(&p, &task, "status", &[]).await?;
        assert_eq!(state["complete"], true);
        assert_eq!(state["total"], 2);
        assert_eq!(state["mismatched"], 0);
        assert_eq!(state["matched"], 2);
        for args in [
            [
                "--plan",
                "stale",
                "--checkpoint",
                "receipts",
                "--limit",
                "1",
            ],
            ["--plan", hash, "--checkpoint", "../escape", "--limit", "1"],
            ["--plan", hash, "--after", cursor, "--limit", "1"],
        ] {
            assert!(backfill(&p, &task, "resume", &args).await.is_err());
        }
        let start = backfill(
            &p,
            &task,
            "resume",
            &["--plan", hash, "--checkpoint", "receipts", "--limit", "1"],
        )
        .await?;
        assert_eq!(start["scanned"], 1);
        assert_eq!(start["filled"], 0);
        assert_eq!(start["complete"], false);
        let end = backfill(
            &p,
            &task,
            "resume",
            &["--plan", hash, "--limit", "2", "--checkpoint", "receipts"],
        )
        .await?;
        assert_eq!(end["pass"], 1);
        assert_eq!(end["scanned"], 1);
        assert_eq!(end["complete"], true);
        Ok(())
    }
}
