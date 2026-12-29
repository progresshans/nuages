//! The bundled reference runs without a Cargo project, compiler or database.
//! Application commands continue to own their own argument handling and help.
use crate::{new, scaffold};
use std::{ffi::OsString, io};

const OVERVIEW: &str = "\
Nuages — create and run a Rust web application

  nuages new <directory> [--template board|minimal|api] [--rev <40-hex-commit> | --registry NAME]
  nuages new-module <directory> [--rev <40-hex-commit> | --registry NAME]
  nuages check                    Validate declarations or inspect deployment settings and a DB
  nuages describe                 Print OpenAPI JSON
  nuages run [--no-workers]       Serve HTTP with or without automatic workers
  nuages dev                      Rebuild on edits (macOS and Linux)
  nuages app --help               List this project's commands through Cargo
  nuages app <name> [arguments]   Run a project command

  nuages migrations --help        Make, review, apply or undo migrations
  nuages schema init <model>      Print a read-only Rust schema draft
  nuages schema access            Inspect registered model access paths
  nuages inspectdb [--json] [table ...]  Draft models from a database
  nuages preview-delete <app.Model> <id>  Count managed references without deleting
  nuages manage --help            Manage existing accounts and staff permissions
  nuages tasks --help             Run workers and inspect or resolve queued work
  nuages jobs                     Deliver ready local notifications
  nuages collectstatic <dir>      Collect registered static assets
  nuages cleanup                  Remove eligible unused files

Use nuages <command> --help for a command or nuages help migrations make
for a subcommand. Other topics include nuages help login, nuages help testing
and nuages help troubleshooting. Use nuages --version to inspect this CLI.";

const RUN: &str = "\
nuages run [--no-workers]
nuages run --expanded-from N|app.name[,app.name...] --through CHECKSUM

Run the application's default Cargo binary from the directory with Cargo.toml.
--no-workers disables automatic notification delivery, scheduling and task
processing in this server. HTTP can still write and call external services.
Isolate other workers and service clients separately. Explicit jobs and
tasks commands still run.
NUAGES_BIND defaults to 127.0.0.1:8000. NUAGES_ORIGIN overrides App::origin.
With neither origin set, the origin defaults to HTTP on the bound address.
DATABASE_URL selects a configured database. Review pending migrations with
nuages migrations plan.";

const DEV: &str = "\
nuages dev

Run on macOS or Linux from the application package directory. Set package.default-run
in Cargo.toml if it declares multiple binaries. The server uses the same bind and
origin settings as nuages run.

Watch Cargo.toml, build.rs, the binary entry point, src/, templates/, assets/
and static/. After a successful build, stop the previous server and start the
selected binary with run. A compiler error leaves the previous server running.
Fix the source and save again. Ctrl+C stops development and its child processes.

Run migrations separately. The child runs automatic workers by default.
Use nuages run --no-workers for HTTP only. Start a separate frontend dev
server when using browser hot reload.";

const MIGRATIONS: &str = "\
nuages migrations <command> [options]

  check                  Compare declarations and local migration files offline
  make [--dry-run]       Record a migration or preview its contents
  graph                  Show app dependencies and offline target plans
  constraints [--verify] Report model keys, references, checks and index support as JSON
  status                 Compare installed and recorded migrations
  plan                   Review pending database steps
  rollout --from N|app.name[,app.name...] [--impact]  Inspect a transition and optional engine risks offline
  apply                  Apply the reviewed steps
  revert                 Undo a reversible migration
  baseline               Compare an existing database with migration 1
  rename-grants          Inspect or transfer staff grants after a model rename
  branch | merge         Copy or combine histories
  squash                 Prepare a shorter history for new installs
  backfill               Plan, run and resume a data copy in batches

Use nuages migrations make --help for --fill and schema changes.
Use nuages migrations <command> --help for each command's arguments.";

const MAKE: &str = r#"nuages migrations make [--dry-run] [schema changes ...]
nuages migrations make --dry-run --review [--json] [--app APP --name NAME]
nuages migrations make [--dry-run] --data <registered_name> <positive_version>
nuages migrations make [--dry-run] --app APP --name NAME [--depends app.name]... [--join]

Select one app by model label prefix. Record referenced apps first. Use the
nuages app for framework modules. Local heads and foreign keys imply edges.
Use --join alone to join independent heads of the selected app. Keep numbered
files unchanged once an app migration is recorded.

Run --dry-run first to preview the next migration as JSON without writing
files or opening the database. Omit it to record the migration. Record a
registered data migration separately from schema changes.

Use --dry-run --review for a list of automatic changes and decisions.
Add --json for structured output. A blocker means the automatic change
cannot be recorded as-is. Review every possible rename and supply historical
values explicitly, then run --dry-run with the chosen options.

  --widen <app.Model> <field>
  --rename <app.Model> <from> <to>
  --rename-model <old.Model> <new.Model>
  --nullability <app.Model> <field> required|optional
  --foreign-key <app.Model> <physical_column>
  --fill <app.Model> <field> <JSON literal>
  --drop-column <app.Model> <old_field>
  --drop-table <old.Model>

Use --widen to increase or remove an unindexed text field's length limit.
Keep writes compatible with old applications until they have been retired.

Use --nullability after changing the model. The direction must match
the new declaration. Reconcile the data and stop old writers before
applying a required column. This command never fills rows.

Use --fill for a new required field on existing rows. Supply one JSON string,
boolean or signed integer per flag. A fill applies once. It does not set a
default for future inserts. The migration records the value, so never include
secrets. In a POSIX shell, quote the entire JSON string as follows.

  nuages migrations make --dry-run --fill library.Book section '"general"'
  nuages migrations make --dry-run --fill library.Book copies 1

Review the file and nuages migrations plan before applying it. Back up the
database before irreversible removals."#;

const BACKFILL: &str = "\
nuages migrations backfill plan <model> <from> <to>
nuages migrations backfill status <model> <from> <to>
nuages migrations backfill step <model> <from> <to> --plan <fingerprint> --limit <rows> [--after <id>]
nuages migrations backfill resume <model> <from> <to> --plan <fingerprint> --checkpoint <name> --limit <rows>

A single source can also copy between portable and native representations
of the same bool, date, local time, UTC or decimal type. Use a required
source and a nullable destination with the same precision and scale.
For two integer inputs replace <from> with --sum <left> <right> or
--product <left> <right>. Only NULL destinations are filled. A step uses
one transaction across organizations. Resume uses a project-local cursor.
Check status before switching readers to the new field.";

const MANAGE: &str = "\
nuages manage <command> <username> [arguments]

  staff     Enable staff status and optionally grant a group permission
  rights    Set direct model permissions or delegate permission editing
  verify    Record an address after independent ownership verification
  mfa       Set up a staff authenticator when configured

Each command names an existing local account by username, including when
the app uses email for login. See nuages manage <command> --help.";

pub(super) const STAFF: &str = "\
nuages manage staff <username>
nuages manage staff <username> --group <group> --grant <permission>

The first form only enables staff status. To set one person's model
permissions, see nuages manage rights --help.

The second form also adds this user to the named group and grants the
permission to the entire group. Review the membership before running it.
Affected users must sign in again.

  nuages manage staff reviewer --group editors --grant board.publish";

const RIGHTS: &str = "\
nuages manage rights <username> <app.Model> view,add,change,delete|none
nuages manage rights <username> --manager on|off

Choose comma-separated actions to replace one staff user's direct model
permissions. Use none to remove the direct grant. Group grants remain.
--manager controls the permission editor separately from model access.

  nuages manage rights editor library.Book view,change";

const VERIFY: &str = "\
nuages manage verify <username> <email>

Record an address for an existing local account only after independently
confirming ownership. This command sends no verification email. In email
login mode this changes the login address. In username mode it sets the
verified recovery address. See nuages help login for sign-in and recovery.";

const TASKS: &str = "\
nuages tasks <command> [arguments]

  backlog           Inspect aggregate queue state without claiming work
  list              Inspect task metadata and generations
  history <id>      Inspect one task's state changes
  run               Schedule and process due tasks once
  worker            Run continuously
  stop | replay     Act on one current generation
  resolve           Reconcile an uncertain delivery against a receipt

Use nuages tasks list --help for filters and pagination.";

const TASK_LIST: &str = "\
nuages tasks list [--state queued|running|done|stopped|unknown]
                  [--since <RFC3339>] [--until <RFC3339>]
                  [--request-id <32 hex digits>] [--limit <rows>] [--after <cursor>]

With no options, print all task metadata as JSON Lines. Options select one
JSON page (default 20 rows). Pass --after the returned next cursor and keep
the same filters until next is null. Creation times include --since and
exclude --until. Use an explicit UTC offset or Z.";

const LOGIN: &str = "\
Signing in

Use /auth/login/ in an HTML application with accounts. Where enabled,
register at /auth/signup/ and sign in separately. Username mode accepts
the username. Email mode requires the verified login address.

For the browser API, read /api/session/ first. Keep the session cookie
and send the current CSRF token and matching Origin to /api/auth/login/.
Keep passwords out of shell arguments. Use the configured recovery flow
at /auth/password/reset/ when available.

Password failure counting is opt-in. Board uses Accounts::login_failure_limit
for ten failures per identifier in five minutes. If all password login paths
are protected elsewhere, declare Accounts::external_login_limit. Review
nuages check --deploy before serving requests. Honor Retry-After on HTTP 429.
For HTTP 503, compare Auth::password_snapshot() with database connection
failures before changing limits.

Use nuages manage staff --help for staff access.
Use nuages manage verify --help after verifying address ownership.";

const TESTING: &str = r#"Testing a generated application

Start with cargo test --test ownership in a new project.
For a query count in Board, save this as tests/reader.rs and run
cargo test --test reader. For Notes use notes_app::app() and /api/notes/.

  #[cfg(feature = "sqlite")]
  #[tokio::test]
  async fn reader() -> nuages::Result<()> {
      let app = board_app::app().test().await?;
      let mut client = app.user("reader").await?;
      let (reply, stats) = nuages::data::measure_queries(client.get("/api/articles/")).await;
      reply?.expect_status(200);
      println!("SQL statements = {}", stats.statements);
      app.close().await
  }

Each TestApp builds the current schema in a temporary SQLite project.
It never opens the configured database or starts a listener. Use app.client()
for a guest, app.test_user("reader") for explicit setup before login and
app.staff::<M>(name, grants) for a model with staff permissions enabled.
Use app.test_verified_user(name, address) for a preverified test address.
Check ownership verification and MFA through the actual sign-in paths.
Read local account mail with app.take_account_mail() before app.restart().
Use app.run_ready_tasks(limit) to process due work. Use test doubles for
external services called by application code.
Use an explicit test Project to exercise different migration histories."#;

const TROUBLESHOOTING: &str = "\
Troubleshooting

Run project commands in the directory containing the application's Cargo.toml.
For compiler diagnostics run cargo check there. Start with the source location
and the named model or field. For registration errors run nuages check.
Inspect operation names and request fields with nuages describe.

For local history, run nuages migrations check. Preview changes with
nuages migrations make --dry-run. Verify DATABASE_URL before running
nuages migrations status and nuages migrations plan. Review the reported steps
before changing data.

For a busy port, stop the other listener or set NUAGES_BIND and a matching
NUAGES_ORIGIN. For SQL query counts in isolation see nuages help testing.";

fn migrations(action: &str) -> Option<&'static str> {
    Some(match action {
        "" => MIGRATIONS,
        "make" => MAKE,
        "graph" => {
            "nuages migrations graph\nnuages migrations graph [--reverse] --target app.name\n\nShow the numbered prefix, app migrations and heads as JSON without a database. A target includes its prerequisites, or all dependents with --reverse. Use migrations plan to check the actual installed state and reversibility."
        }
        "check" => {
            "nuages migrations check\n\nCompare current declarations with the migration files without opening a database."
        }
        "rollout" => {
            "nuages migrations rollout --from N|app.name[,app.name...] [--impact]\n\nCompare a numbered prefix or a set of app migrations and their dependencies to this app. No database is opened. --impact validates DATABASE_URL and compiles the configured plan to show affected tables, lock and copy risks, and worker coordination. No durations or online guarantees. Verify the source against migrations status. Only nullable scalar additions can enable run --expanded-from SOURCE --through CHECKSUM on a previous binary supplied with the complete newer migration files. This disables automatic workers and still requires the installed tip to match."
        }
        "constraints" => {
            "nuages migrations constraints [--verify]\n\nShow the model constraint plan for the configured database as JSON. Add --verify to inspect the existing database and require current, matching migrations without applying changes."
        }
        "status" => {
            "nuages migrations status [--json]\n\nCompare the selected database's installed migrations with local history.\nUse --json for app identities, squash coverage and recovery commands.\nReview migrations plan before changes. After resuming an interrupted step,\ncheck the original target for any remaining work."
        }
        "plan" => {
            "nuages migrations plan [--target N|app.name]\nnuages migrations plan --unapply app.name\nnuages migrations plan --reverse [--target N]\nnuages migrations plan --squashed\n\nPreview forward or reverse steps for the selected database. Use --squashed\nonly for an empty installation with a reviewed replacement history."
        }
        "apply" => {
            "nuages migrations apply [--target N|app.name]\nnuages migrations apply --squashed\n\nApply through N, a named app change and its prerequisites, or all pending migrations. Review nuages migrations\nplan first. Use --squashed only for a fresh installation."
        }
        "revert" => {
            "nuages migrations revert [--target N]\nnuages migrations revert --unapply app.name\n\nUse --unapply to undo that node and its installed dependents while preserving unrelated work. Review migrations plan --unapply app.name first.\n\nUndo one reversible step by default or return to N. Back up the database\nand review nuages migrations plan --reverse before reverting."
        }
        "baseline" => {
            "nuages migrations baseline [--write]\n\nCompare existing tables with migration 1. Only --write registers it. Server\ndatabases need a trusted NUAGES_BASELINE_REFERENCE_URL."
        }
        "rename-grants" => {
            "nuages migrations rename-grants <old.Model> <new.Model> [--apply]\n\nInspect direct, group and destination grants in the installed database.\nBack up and stop writers before --apply. Only the four exact staff CRUD\nnames move. Resolve any conflict before retrying. Affected accounts must\nsign in again. The original applied model rename must be present."
        }
        "branch" => {
            "nuages migrations branch <new-directory> [--at N|app.name[,app.name...]]\n\nCopy all files or a selection and its prerequisites to a new directory.\nInclude only applicable squash manifests."
        }
        "merge" => {
            "nuages migrations merge <incoming-migrations> [--ordered] [--write]\nnuages migrations merge <incoming-migrations> --ordered --json\nnuages migrations merge <incoming-migrations> --ordered --write --reviewed SHA256\nnuages migrations merge <incoming-migrations> --apps [--write --reviewed SHA256]\n\nUse --apps to review immutable app files and applicable manifests. Write\nwith the fingerprint from this JSON review, then join multiple heads with\nmigrations make --app APP --name NAME --join.\n\nFor numbered files, review each parent, fork and proposed append without opening a DB. Use\nthe review fingerprint when writing to reject changed inputs. A conflict\nprints a JSON report and exits unsuccessfully. Rerun the preview after\na partial write or any change.\n\nPreview combined history. Use --ordered to retain separate model and\nconstraint steps. Only --write creates the merged files."
        }
        "squash" => {
            "nuages migrations squash N|app.name[,app.name...] [--write]\n\nPreview or write a replacement through N or a set of app changes and their dependencies for new installs. Keep the original files."
        }
        "backfill" => BACKFILL,
        _ => return None,
    })
}

fn tasks(action: &str) -> Option<&'static str> {
    Some(match action {
        "" => TASKS,
        "list" => TASK_LIST,
        "backlog" => {
            "nuages tasks backlog\n\nPrint a JSON sample of queue counts without claiming work."
        }
        "history" => {
            "nuages tasks history <id>\n\nPrint the state changes for one task as JSON Lines."
        }
        "run" => {
            "nuages tasks run\n\nSchedule due tasks and process ready work until the queue has no due items."
        }
        "worker" => {
            "nuages tasks worker\n\nPoll continuously for scheduled and queued work. Stop with Ctrl+C."
        }
        "stop" => {
            "nuages tasks stop <id> <generation>\n\nRequest a stop using the current generation from nuages tasks list."
        }
        "replay" => {
            "nuages tasks replay <id> <generation>\n\nCheck delivery history before replaying a task. Use its current generation."
        }
        "resolve" => {
            "nuages tasks resolve <id> <generation> delivered|not-delivered\n\nCheck the provider's receipt first. Record its delivery outcome for the\ncurrent generation from nuages tasks list."
        }
        _ => return None,
    })
}

fn reference(command: &str, action: &str) -> Option<&'static str> {
    Some(match command {
        "new" => new::HELP,
        "new-module" => scaffold::HELP,
        "app" => {
            "nuages app --help\nnuages app <name> [arguments]\n\nRun these in the project root. The app provides its own command list."
        }
        "dev" => DEV,
        "run" => RUN,
        "check" => {
            "nuages check [--deploy] [--database] [--format human|json]\n\n\
Validate application and module declarations without opening a database.\n\
--deploy also checks listener, public origin, mail and shutdown settings.\n\
--database verifies installed migrations and declared indexes without writing.\n\
--format json writes one report to stdout. Errors return a non-zero status."
        }
        "describe" => {
            "nuages describe\n\nPrint the application's OpenAPI document as JSON without starting a server."
        }
        "schema" if action == "access" => {
            "nuages schema access\n\nList model and named report paths as JSON. No database connection, permission grant or per-user decision is made."
        }
        "schema" if matches!(action, "" | "init") => {
            "nuages schema init <model>\n\nPrint a read-only schema draft for a registered model. Review it before use."
        }
        "preview-delete" => {
            "nuages preview-delete <app.Model> <id>\n\nTrusted operators only. Check installed migrations and count references\nin a read-only snapshot. Reports direct references and those reached by\nCascade. No row is deleted, no permission is granted, and triggers and\nunmanaged references are outside this report."
        }
        "inspectdb" => {
            "nuages inspectdb [--json] [table ...]\n\nUse physical table names or omit them to inspect all user tables.\nReview the Rust draft on stdout and warnings on stderr. With --json,\ncheck each table status and column issue, including missing tables.\nOnly generated tables are included in the Rust source."
        }
        "collectstatic" => {
            "nuages collectstatic <directory>\n\nCollect registered /static/ assets into a new project subdirectory."
        }
        "cleanup" => "nuages cleanup\n\nRemove eligible unused local attachments.",
        "jobs" => "nuages jobs\n\nDeliver ready local notifications and exit.",
        "migrations" => return migrations(action),
        "manage" => match action {
            "" => MANAGE,
            "staff" => STAFF,
            "rights" => RIGHTS,
            "verify" => VERIFY,
            "mfa" => {
                "nuages manage mfa <username>\n\nEnroll or replace a staff authenticator on a trusted terminal when staff MFA\nis configured. Save the one-time recovery codes offline."
            }
            _ => return None,
        },
        "tasks" => return tasks(action),
        _ => return None,
    })
}

// Never interpolate supplied operands into help or diagnostics. They may
// contain account names, addresses, or private local paths.
pub(super) fn print(args: &[OsString], topics: bool) -> io::Result<()> {
    let args = match args.split_last() {
        Some((last, prefix)) if last == "--help" || last == "-h" => prefix,
        _ => args,
    };
    let command = args.first().and_then(|arg| arg.to_str());
    let action = args.get(1).and_then(|arg| arg.to_str()).unwrap_or("");
    let text = match command {
        None if args.is_empty() => Some(OVERVIEW),
        Some("login") if topics => Some(LOGIN),
        Some("testing") if topics => Some(TESTING),
        Some("troubleshooting") if topics => Some(TROUBLESHOOTING),
        Some(command) => reference(command, action),
        None => None,
    };
    println!(
        "{}",
        text.ok_or_else(|| io::Error::other("unknown help topic. See nuages --help"))?
    );
    Ok(())
}
