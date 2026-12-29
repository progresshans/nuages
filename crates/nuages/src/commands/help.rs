pub(super) const HELP: &str = "\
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
  migrations make --dry-run --review [--json] [--app APP --name NAME]
      List automatic changes and decisions without writing files or choosing data values.
  migrations make [--dry-run] --widen <app.Model> <field>
      Increase or remove the text length limit in the new declaration.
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
