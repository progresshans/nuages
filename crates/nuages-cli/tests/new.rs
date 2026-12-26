use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn cli(cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nuages"));
    command.current_dir(cwd).env_remove("NUAGES_SOURCE");
    command
}

#[test]
fn creates_a_standalone_project_with_a_relative_dependency() {
    let tmp = tempdir().unwrap();
    // Exercise relocation from outside the checkout, including when these
    // tests are run against the unpacked CLI without its original workspace.
    let source = tmp.path().join("relocated");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("Cargo.toml"), "[workspace]\n").unwrap();
    for name in ["nuages", "nuages-derive"] {
        let package = source.join("crates").join(name);
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(
            package.join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\n"),
        )
        .unwrap();
        fs::write(package.join("src/lib.rs"), "").unwrap();
    }
    let result = cli(tmp.path())
        .env("NUAGES_SOURCE", "relocated")
        .args(["new", "apps/my-board"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let dir = tmp.path().join("apps/my-board");
    let manifest = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    let dependency = manifest
        .split("path = \"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert!(Path::new(dependency).is_relative());
    assert_eq!(
        dir.join(dependency).canonicalize().unwrap(),
        source.join("crates/nuages").canonicalize().unwrap()
    );
    assert!(dir.join("src/main.rs").is_file());
    assert!(dir.join("migrations").is_dir());
    assert!(dir.join("licenses/nuages/LICENSE-MIT").is_file());
    assert!(dir.join("licenses/nuages/LICENSE-APACHE").is_file());
    assert!(!dir.join("LICENSE").exists());
    assert!(!dir.join(".local").exists());
    assert!(
        fs::read_to_string(dir.join(".gitignore"))
            .unwrap()
            .contains(".local/")
    );
}

#[test]
fn pins_a_reviewed_commit_without_requiring_a_checkout_or_network() {
    let tmp = tempdir().unwrap();
    let sha = "ABCDEF1234567890ABCDEF1234567890ABCDEF12";
    let result = cli(tmp.path())
        .env("PATH", tmp.path())
        .args(["new", "site", "--rev", sha])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest = fs::read_to_string(tmp.path().join("site/Cargo.toml")).unwrap();
    assert!(manifest.contains(r#"git = "https://github.com/progresshans/nuages""#));
    assert!(manifest.contains(&format!("rev = \"{}\"", sha.to_ascii_lowercase())));
    assert!(manifest.contains(&format!("version = \"={}\"", env!("CARGO_PKG_VERSION"))));
    assert!(!manifest.contains("path ="));
    for invalid in ["", "main", "ab54f9c", &"X".repeat(40), &format!("{sha}\"")] {
        let output = cli(tmp.path())
            .args(["new", "other/site", "--rev", invalid])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("40-digit"));
    }
    let output = cli(tmp.path())
        .env("NUAGES_SOURCE", tmp.path())
        .args(["new", "other/site", "--rev", sha])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("NUAGES_SOURCE"));
    assert!(!tmp.path().join("other").exists());
}

#[test]
fn refuses_existing_paths_bad_names_and_missing_runtime() {
    let tmp = tempdir().unwrap();
    let board = tmp.path().join("board");
    fs::create_dir(&board).unwrap();
    fs::write(board.join("Cargo.toml"), "local data").unwrap();
    for name in ["board", "bad name", "..", "-bad", "0invalid", ""] {
        assert!(
            !cli(tmp.path())
                .args(["new", name])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert_eq!(
        fs::read_to_string(board.join("Cargo.toml")).unwrap(),
        "local data"
    );
    let result = cli(tmp.path())
        .env("NUAGES_SOURCE", tmp.path())
        .args(["new", "newapp"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("NUAGES_SOURCE"));
    assert!(!tmp.path().join("newapp").exists());
}

#[cfg(unix)]
#[test]
fn forwards_arguments_verbatim_and_preserves_exit_status() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempdir().unwrap();
    let cargo = tmp.path().join("cargo");
    fs::write(&cargo, "#!/bin/sh\nprintf '<%s>\\n' \"$@\"\nexit 23\n").unwrap();
    fs::set_permissions(cargo, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(tmp.path().join("Cargo.toml"), "").unwrap();
    let output = cli(tmp.path())
        .env("PATH", tmp.path())
        .args(["manage", "staff", "A B"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(23));
    assert_eq!(
        output.stdout,
        b"<run>\n<--quiet>\n<-->\n<manage>\n<staff>\n<A B>\n"
    );
    // Only the project's binary knows the list of application commands.
    for (args, forwarded) in [
        (&["app", "viewer", "A B"][..], "<app>\n<viewer>\n<A B>\n"),
        (&["app", "--help"][..], "<app>\n<--help>\n"),
        (&["app", "invite", "-h"][..], "<app>\n<invite>\n<-h>\n"),
    ] {
        let app = cli(tmp.path())
            .env("PATH", tmp.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(app.status.code(), Some(23));
        assert_eq!(
            String::from_utf8(app.stdout).unwrap(),
            format!("<run>\n<--quiet>\n<-->\n{forwarded}")
        );
    }
    let static_files = cli(tmp.path())
        .env("PATH", tmp.path())
        .args(["collectstatic", "release"])
        .output()
        .unwrap();
    assert_eq!(static_files.status.code(), Some(23));
    assert_eq!(
        static_files.stdout,
        b"<run>\n<--quiet>\n<-->\n<collectstatic>\n<release>\n"
    );
}

#[test]
fn subcommand_help_does_not_require_a_project_or_cargo() {
    let tmp = tempdir().unwrap();
    for args in [
        &["run", "--help"][..],
        &["check", "-h"],
        &["collectstatic", "--help"],
        &["manage", "staff", "--help"],
        &["migrations", "apply", "-h"],
        &["schema", "init", "--help"],
        &["jobs", "--help"],
        &["tasks", "list", "--help"],
        &["cleanup", "-h"],
    ] {
        let output = cli(tmp.path())
            .env("PATH", tmp.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains(args[0]));
    }
}

#[cfg(unix)]
#[test]
fn forwarding_to_another_copy_of_the_cli_stops_before_the_next_cargo_call() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempdir().unwrap();
    let other = tmp.path().join("other-nuages");
    fs::copy(env!("CARGO_BIN_EXE_nuages"), &other).unwrap();
    fs::write(tmp.path().join("Cargo.toml"), "").unwrap();
    let cargo = tmp.path().join("cargo");
    // A second call exits immediately so a regression cannot loop the test.
    fs::write(
        &cargo,
        r#"#!/bin/sh
if [ "$CARGO_CALLED" = yes ]; then exit 77; fi
export CARGO_CALLED=yes
shift 3
exec "$OTHER_CLI" "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let output = cli(tmp.path())
        .env("PATH", tmp.path())
        .env("OTHER_CLI", other)
        .env_remove("CARGO_CALLED")
        .arg("check")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("application directory"));
}
