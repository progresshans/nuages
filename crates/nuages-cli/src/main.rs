//! Project creation is handled locally. The app owns command behavior so the
//! CLI never has to load a second model registry or connect to the database.
#![forbid(unsafe_code)]

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod dev;
mod new;
mod scaffold;

use std::{
    env,
    ffi::OsString,
    io,
    path::Path,
    process::{Command, ExitCode},
};

const HELP: &str = "\
Nuages — create and run a Rust web application

  nuages new <directory> [--template board|minimal|api] [--rev <40-hex-commit>]
                                   Create Board (default), HTML Notes or API-only Notes
  nuages new --help                See examples and source selection
  nuages new-module <directory> [--rev <40-hex-commit>]
                                   Create a reusable module for HTML or API-only hosts
  nuages app --help                List application commands in this project
  nuages app <name> [arguments]    Run an application command
  nuages check                     Validate application declarations
  nuages describe                  Describe the registered application
  nuages collectstatic <directory>  Collect /static/ files into a new project subdirectory
  nuages schema init <model>       Print a read-only schema draft
  nuages inspectdb [table ...]     Draft Rust models from the existing database catalog
                                    Review warnings on stderr before using the output
  nuages migrations check          Compare storage declarations with migration files offline
  nuages migrations baseline [--write]
      Verify existing tables against migration 1. Register only with --write
      Server databases need a trusted NUAGES_BASELINE_REFERENCE_URL
  nuages migrations make [--dry-run] [--rename <app.Model> <from> <to>]...
  nuages migrations make [--dry-run] --foreign-key <app.Model> <physical_column>
  nuages migrations make [--dry-run] --rename-model <old.Model> <new.Model>
  nuages migrations make [--dry-run] --drop-column <app.Model> <old_field>
  nuages migrations make [--dry-run] --drop-table <old.Model>
      Review and back up before applying an irreversible removal
  nuages migrations make [--dry-run] --data <registered_name> <version>
      Preview changes as JSON without writing or connecting (--dry-run), or record changes
  nuages migrations squash <through> [--write]
      Review or write a replacement for empty installs. Keep the original files
  nuages migrations plan --squashed | apply --squashed
      Use the latest reviewed prefix on a new installation
  nuages migrations branch <new-directory> [--at N]
      Copy an exact history prefix and its applicable squash manifests
  nuages migrations merge <incoming-migrations> [--ordered] [--write]
      Preview a combined file, or preserve separate model and constraint steps with --ordered
  nuages migrations plan [--target N]   Review pending statements through N
  nuages migrations apply [--target N]  Apply pending migrations through N
  nuages migrations status         Compare installed and recorded migrations
  nuages migrations plan --reverse [--target N]  Review undoing steps after N
  nuages migrations revert [--target N] Undo reversible steps after N (default one)
  nuages migrations backfill plan|status <model> <from> <to>
  nuages migrations backfill step <model> <from> <to> --plan <fingerprint> --limit <rows> [--after <id>]
  nuages migrations backfill resume <model> <from> <to> --plan <fingerprint> --checkpoint <name> --limit <rows>
      Resume one step with a named project-local cursor. Check status before cutover.
      For two integer inputs replace <from> with --sum <left> <right> or --product <left> <right>.
      Fill only NULL destinations across all organizations, in one transaction per step.
  nuages manage staff <user>     Enable staff without joining a group
  nuages manage rights <user> <model> view,add,change,delete|none
  nuages manage rights <user> --manager on|off
  nuages manage staff <user> <permission>
      Promote an existing user, add them to editors, and grant the permission
      to the entire editors group. Affected users must sign in again.
  nuages manage verify <user> <email>
  nuages manage mfa <user>      Enroll a staff authenticator when configured
      Set a verified recovery address for an existing local account.
  nuages jobs                      Process local notifications
  nuages tasks backlog             Sample the shared queue as JSON without claiming work
  nuages tasks run | worker         Drain due tasks once or poll continuously
  nuages tasks list [--state queued|running|done|stopped|unknown]
      [--since <RFC3339>] [--until <RFC3339>] [--request-id <32 hex digits>]
      [--limit <positive rows>] [--after <cursor>]
      Options select one JSON page. Bare list keeps JSON Lines.
  nuages tasks history <id>         Inspect one task's changes
  nuages tasks stop|replay <id> <generation>
  nuages tasks resolve <id> <generation> delivered|not-delivered
  nuages cleanup                   Clean up local files
  nuages run                       Start the server
  nuages dev                       Rebuild on edits and restart the server on success
  nuages --help | --version

Run application commands in the project root. Without --rev, set NUAGES_SOURCE
to choose a source directory. Otherwise the CLI checks its build directory,
then the current directory and its parents. Do not mix NUAGES_SOURCE and --rev.
NUAGES_BIND defaults to 127.0.0.1:8000. NUAGES_ORIGIN defaults to HTTP on
that address.";

fn main() -> ExitCode {
    match run(env::args_os().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("nuages: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<OsString>) -> io::Result<()> {
    let command = args.first().and_then(|s| s.to_str());
    let help = args
        .last()
        .is_some_and(|arg| arg == "--help" || arg == "-h");
    match command {
        None if args.is_empty() => println!("{HELP}"),
        Some("-h" | "--help" | "help") => println!("{HELP}"),
        Some("new") if help => println!("{}", new::HELP),
        Some("-V" | "--version") => println!("nuages {}", env!("CARGO_PKG_VERSION")),
        Some("new") => {
            let destination = new::create(&args[1..])?;
            println!(
                "Created {}. In that directory, run nuages check, then nuages migrations make, plan and apply.",
                destination.display()
            );
        }
        Some("dev") if help => println!("usage: nuages dev"),
        Some("dev") if args.len() != 1 => return Err(io::Error::other("usage: nuages dev")),
        Some("dev") => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            return dev::run(project_dir()?);
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            return Err(io::Error::other(
                "nuages dev currently requires macOS or Linux",
            ));
        }
        // Application command help is generated by the project itself.
        Some("app") => return forward(args),
        Some("new-module") if help => println!("{}", scaffold::HELP),
        Some("new-module") => scaffold::create(&args[1..])?,
        Some(
            "check" | "describe" | "migrations" | "schema" | "inspectdb" | "run" | "manage"
            | "jobs" | "tasks" | "cleanup" | "collectstatic",
        ) => {
            if !help {
                return forward(args);
            }
            println!("{HELP}");
        }
        _ => return Err(io::Error::other("unknown command. See nuages --help")),
    }
    Ok(())
}

const FORWARDED_FROM: &str = "_NUAGES_CLI_FORWARDED_FROM";

fn project_dir() -> io::Result<std::path::PathBuf> {
    // Cargo can select the CLI itself as the package's default binary.
    // Track the working directory, not a particular executable or checkout.
    let cwd = env::current_dir()?;
    if env::var_os(FORWARDED_FROM).as_deref() == Some(cwd.as_os_str()) {
        return Err(io::Error::other(
            "Cargo started the nuages CLI again. Run this command in the application directory with the app as Cargo's default binary.",
        ));
    }
    if !Path::new("Cargo.toml").is_file() {
        return Err(io::Error::other(
            "run this command from the project root containing Cargo.toml",
        ));
    }
    Ok(cwd)
}

fn forward(args: Vec<OsString>) -> io::Result<()> {
    let cwd = project_dir()?;
    let mut cargo = Command::new("cargo");
    cargo
        .env(FORWARDED_FROM, cwd)
        .args(["run", "--quiet", "--"])
        .args(args);
    #[cfg(unix)]
    {
        // Replace the wrapper so shutdown signals and exit codes reach the app.
        use std::os::unix::process::CommandExt;
        Err(cargo.exec())
    }
    #[cfg(not(unix))]
    {
        std::process::exit(cargo.status()?.code().unwrap_or(1))
    }
}
