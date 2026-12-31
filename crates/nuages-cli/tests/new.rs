use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn cli(cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nuages"));
    command.current_dir(cwd).env_remove("NUAGES_SOURCE");
    command
}

fn checkout(parent: &Path) -> std::path::PathBuf {
    let source = parent.join("relocated");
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
    source
}

#[test]
fn creates_a_standalone_project_with_a_relative_dependency() {
    let tmp = tempdir().unwrap();
    // Exercise relocation from outside the checkout, including when these
    // tests are run against the unpacked CLI without its original workspace.
    let source = checkout(tmp.path());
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
    assert!(manifest.contains(r#"template = "board""#));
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
    assert!(dir.join("tests/ownership.rs").is_file());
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
fn notes_starters_select_only_their_own_features_and_work_offline() {
    let tmp = tempdir().unwrap();
    let local = checkout(tmp.path());
    let commit = "abcdef1234567890abcdef1234567890abcdef12";
    for template in ["minimal", "api"] {
        let project = format!("notes-{template}");
        let result = cli(tmp.path())
            .env("NUAGES_SOURCE", &local)
            .args(["new", "--template", template, &project])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let dir = tmp.path().join(&project);
        let manifest = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(manifest.contains("default-features = false"));
        assert_eq!(manifest.contains("html"), template == "minimal");
        assert!(!manifest.contains("images"));
        assert!(dir.join("licenses/nuages/NOTICE.md").is_file());
        assert!(dir.join("migrations").is_dir());
        // Cargo reads the generated package and targets without resolving
        // Nuages dependencies or compiling a second application.
        let metadata = Command::new(env!("CARGO"))
            .current_dir(&dir)
            .args([
                "metadata",
                "--format-version",
                "1",
                "--no-deps",
                "--offline",
            ])
            .output()
            .unwrap();
        assert!(
            metadata.status.success(),
            "{}",
            String::from_utf8_lossy(&metadata.stderr)
        );
        let json = String::from_utf8(metadata.stdout).unwrap();
        assert!(json.contains(&format!(r#""default_run":"{project}""#)));
        assert!(json.contains(r#""name":"ownership""#));
        assert!(json.contains(&format!(r#""template":"{template}""#)));

        let pinned = format!("pinned-{template}");
        let result = cli(tmp.path())
            .env("PATH", tmp.path())
            .args(["new", &pinned, "--rev", commit, "--template", template])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let pin = tmp.path().join(pinned);
        let pinned_manifest = fs::read_to_string(pin.join("Cargo.toml")).unwrap();
        assert!(pinned_manifest.contains(commit) && !pinned_manifest.contains("path ="));
        let mut modules = vec![
            "src/lib.rs",
            "src/models.rs",
            "src/routes.rs",
            "src/main.rs",
            "tests/ownership.rs",
        ];
        if template != "api" {
            modules.push("src/admin.rs");
        } else {
            assert!(!dir.join("src/admin.rs").exists());
        }
        for file in modules {
            assert_eq!(
                fs::read(dir.join(file)).unwrap(),
                fs::read(pin.join(file)).unwrap()
            );
        }

        let existing = dir.join("src/lib.rs");
        fs::write(&existing, "keep local edits").unwrap();
        let retry = cli(tmp.path())
            .env("NUAGES_SOURCE", &local)
            .args(["new", &project, "--template", "board"])
            .output()
            .unwrap();
        assert!(!retry.status.success());
        assert_eq!(fs::read_to_string(existing).unwrap(), "keep local edits");
    }
}

#[test]
fn template_errors_and_help_have_no_filesystem_side_effects() {
    let tmp = tempdir().unwrap();
    for args in [
        &["new", "missing/site", "--template"][..],
        &["new", "missing/site", "--template", "unknown"],
        &[
            "new",
            "missing/site",
            "--template",
            "api",
            "--template",
            "board",
        ],
        &["new", "--template", "minimal"],
        &["new", "missing/site", "--other", "api"],
        &["new", "missing/site", "--rev", "bad", "--template", "api"],
    ] {
        let result = cli(tmp.path()).args(args).output().unwrap();
        assert!(!result.status.success(), "{args:?}");
    }
    let help = cli(tmp.path())
        .env("PATH", tmp.path())
        .args(["new", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--template"));
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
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
    // An older app would interpret this as a grant to every editor.
    let ambiguous = cli(tmp.path())
        .env("PATH", tmp.path())
        .args(["manage", "staff", "private-name", "private-permission"])
        .output()
        .unwrap();
    assert!(!ambiguous.status.success());
    assert!(ambiguous.stdout.is_empty());
    let message = String::from_utf8_lossy(&ambiguous.stderr);
    assert!(message.contains("--group") && message.contains("--grant"));
    assert!(!message.contains("private-"));
    // Only the project's binary knows the list of application commands.
    for (args, forwarded) in [
        (&["run", "--no-workers"][..], "<run>\n<--no-workers>\n"),
        (
            &["check", "--deploy", "--database", "--format", "json"][..],
            "<check>\n<--deploy>\n<--database>\n<--format>\n<json>\n",
        ),
        (
            &[
                "manage",
                "staff",
                "reviewer",
                "--group",
                "press team",
                "--grant",
                "board.publish",
            ][..],
            "<manage>\n<staff>\n<reviewer>\n<--group>\n<press team>\n<--grant>\n<board.publish>\n",
        ),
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

#[test]
fn offline_help_selects_the_requested_operation_and_never_dispatches_user_data() {
    let tmp = tempdir().unwrap();
    let offline = |args: &[&str]| {
        let result = cli(tmp.path())
            .env("PATH", tmp.path())
            .env("DATABASE_URL", "not-a-valid-connection")
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?}");
        assert!(result.stderr.is_empty());
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(
            !text.contains("nuages collectstatic"),
            "unexpected overview for {args:?}"
        );
        text
    };

    assert!(offline(&["run", "--help"]).contains("--no-workers"));
    let make = offline(&["migrations", "make", "--help"]);
    assert_eq!(make, offline(&["help", "migrations", "make"]));
    for flag in ["--dry-run", "--fill", "--rename", "--data"] {
        assert!(make.contains(flag));
    }
    assert_eq!(
        make,
        offline(&[
            "migrations",
            "make",
            "--fill",
            "demo.Item",
            "title",
            "private-value",
            "-h"
        ])
    );
    assert!(offline(&["migrations", "status", "-h"]).contains("installed"));
    assert!(offline(&["tasks", "list", "--help"]).contains("--after"));
    assert!(offline(&["manage", "rights", "--help"]).contains("--manager"));
    let staff = offline(&["manage", "staff", "--help"]);
    assert!(staff.contains("--group") && staff.contains("--grant"));
    assert!(staff.contains("manage rights"));
    let verify = offline(&[
        "manage",
        "verify",
        "private-account",
        "mail@example.test",
        "--help",
    ]);
    assert!(verify.contains("email") && !verify.contains("mail@example.test"));
    assert!(!offline(&["manage", "mfa", "--help"]).contains("recovery address"));
    assert!(offline(&["dev", "--help"]).contains("Cargo.toml"));
    assert!(offline(&["help", "new-module"]).contains("--rev"));
    assert!(offline(&["help", "login"]).contains("/api/auth/login/"));
    let testing = offline(&["help", "testing"]);
    for operation in [
        ".test().await?",
        "app.user(",
        "measure_queries(",
        "app.close().await",
    ] {
        assert!(testing.contains(operation));
    }
    assert!(offline(&["help", "troubleshooting"]).contains("nuages check"));
    assert!(
        !cli(tmp.path())
            .env("PATH", tmp.path())
            .args(["help", "migrations", "unknown"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(tmp.path().read_dir().unwrap().next().is_none());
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

#[test]
fn registry_selection_is_explicit_offline_and_consistent_across_apps_and_modules() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for (name, args) in [
        (
            "notes",
            vec!["new", "--template", "api", "notes", "--registry", "demo-1"],
        ),
        (
            "minimal",
            vec![
                "new",
                "minimal",
                "--registry",
                "demo-1",
                "--template",
                "minimal",
            ],
        ),
        ("store", vec!["new", "--registry", "demo-1", "store"]),
        ("log", vec!["new-module", "log", "--registry", "demo-1"]),
    ] {
        let out = cli(root).env("PATH", root).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let file = fs::read_to_string(root.join(name).join("Cargo.toml")).unwrap();
        let spec = file.lines().find(|l| l.starts_with("nuages = ")).unwrap();
        assert!(spec.contains(&format!(
            r#"version = "={}", registry = "demo-1""#,
            env!("CARGO_PKG_VERSION")
        )));
        assert!(!spec.contains("git = ") && !spec.contains("path = "));
        assert!(!root.join(name).join("Cargo.lock").exists());
    }
    let output = cli(root)
        .env("PATH", root)
        .args(["new-module", "--registry", "crates-io", "public-log"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let file = fs::read_to_string(root.join("public-log/Cargo.toml")).unwrap();
    assert!(!file.contains("registry ="));
    assert!(file.contains(&format!(
        r#"nuages = {{ version = "={}""#,
        env!("CARGO_PKG_VERSION")
    )));
    for command in ["new", "new-module"] {
        for name in [
            "",
            "--rev",
            "https://host.invalid",
            "a/b",
            "a\n",
            "a\"b",
            ".",
        ] {
            assert!(
                !cli(root)
                    .args([command, "other/app", "--registry", name])
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        for args in [
            [command, "other/app", "--registry", "x", "--rev", "3"],
            [command, "other/app", "--registry", "x", "--registry", "y"],
        ] {
            assert!(!cli(root).args(args).output().unwrap().status.success());
        }
        assert!(
            !cli(root)
                .env("NUAGES_SOURCE", root)
                .args([command, "other/app", "--registry", "x"])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert!(!root.join("other").exists());
}
