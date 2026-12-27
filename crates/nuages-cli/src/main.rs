//! Project creation is handled locally. The app owns command behavior so the
//! CLI never has to load a second model registry or connect to the database.
#![forbid(unsafe_code)]

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod dev;
mod help;
mod new;
mod scaffold;

use std::{
    env,
    ffi::OsString,
    io,
    path::Path,
    process::{Command, ExitCode},
};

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
        None if args.is_empty() => return help::print(&[], true),
        Some("-h" | "--help" | "help") => return help::print(&args[1..], true),
        // The project defines its own commands, arguments and help.
        Some("app") => return forward(args),
        _ if help => return help::print(&args, false),
        // Do not forward the old implicit group grant to a pre-upgrade app.
        Some("manage") if args.len() == 4 && args[1] == "staff" => {
            return Err(io::Error::other(help::STAFF));
        }
        Some("-V" | "--version") => println!("nuages {}", env!("CARGO_PKG_VERSION")),
        Some("new") => {
            let destination = new::create(&args[1..])?;
            println!(
                "Created {}. In that directory, run nuages check, then nuages migrations make, plan and apply.",
                destination.display()
            );
        }
        Some("dev") if args.len() != 1 => return Err(io::Error::other("usage: nuages dev")),
        Some("dev") => {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            return dev::run(project_dir()?);
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            return Err(io::Error::other(
                "nuages dev currently requires macOS or Linux",
            ));
        }
        Some("new-module") => scaffold::create(&args[1..])?,
        Some(
            "check" | "describe" | "migrations" | "schema" | "inspectdb" | "preview-delete" | "run"
            | "manage" | "jobs" | "tasks" | "cleanup" | "collectstatic",
        ) => return forward(args),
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
