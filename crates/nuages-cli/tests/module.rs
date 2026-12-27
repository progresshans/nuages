//! Generate through the packaged CLI with no project or Cargo on PATH.
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

const REV: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

fn cli(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nuages"));
    command
        .current_dir(root)
        .env_remove("NUAGES_SOURCE")
        .env("PATH", root);
    command
}

#[test]
fn a_path_library_can_be_installed_by_two_hosts_without_rewriting_them() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let source = root.join("source");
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
    for host in ["api", "html"] {
        let dir = root.join(host);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("Cargo.toml"), "my dependencies").unwrap();
        fs::write(dir.join("src/lib.rs"), "my application").unwrap();
    }
    let run = cli(root)
        .env("NUAGES_SOURCE", &source)
        .args(["new-module", "stock-notes"])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let output = String::from_utf8(run.stdout).unwrap();
    let module = root.join("stock-notes");
    let manifest = fs::read_to_string(module.join("Cargo.toml")).unwrap();
    let relative = manifest
        .split_once("path = \"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    assert!(Path::new(relative).is_relative());
    assert_eq!(
        module.join(relative).canonicalize().unwrap(),
        source.join("crates/nuages").canonicalize().unwrap()
    );
    assert!(!manifest.contains("default-run") && !module.join("migrations").exists());
    assert!(module.join("src/lib.rs").is_file());
    assert!(!module.join("src/main.rs").exists());
    assert!(module.join("licenses/nuages/LICENSE-MIT").is_file());
    assert!(module.join("licenses/nuages/LICENSE-APACHE").is_file());

    let readme = fs::read_to_string(module.join("README.md")).unwrap();
    for guide in [&output, &readme] {
        assert!(
            guide
                .contains(r#"stock-notes = { path = "../stock-notes", default-features = false }"#)
        );
        assert!(guide.contains(r#"features = ["html"]"#));
        assert!(guide.contains(r#".module("stock_notes", stock_notes::install)"#));
        assert!(guide.contains("nuages migrations make --dry-run"));
        assert!(guide.contains("/api/stock-notes/"));
    }
    for host in ["api", "html"] {
        let dir = root.join(host);
        assert_eq!(
            fs::read_to_string(dir.join("Cargo.toml")).unwrap(),
            "my dependencies"
        );
        assert_eq!(
            fs::read_to_string(dir.join("src/lib.rs")).unwrap(),
            "my application"
        );
    }
}

#[test]
fn pinned_modules_are_offline_and_use_the_reviewed_revision() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let help = cli(root).args(["new-module", "--help"]).output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("new-module"));
    let result = cli(root)
        .args(["new-module", "shared/labels", "--rev", REV])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let manifest = fs::read_to_string(root.join("shared/labels/Cargo.toml")).unwrap();
    assert!(manifest.contains(&format!("rev = \"{}\"", REV.to_ascii_lowercase())));
    assert!(manifest.contains(env!("CARGO_PKG_REPOSITORY")));
    assert!(!manifest.contains("path ="));
}

#[test]
fn invalid_destinations_and_source_selection_do_not_replace_existing_files() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("keep")).unwrap();
    fs::write(root.join("keep/Cargo.toml"), "existing project").unwrap();
    fs::write(root.join("module"), "existing file").unwrap();
    for name in [
        "",
        "..",
        "keep",
        "module",
        "bad name",
        "0invalid",
        "nuages",
        "async",
        "gen",
        "sqlite-view",
        "nuages-users",
        "nested/where",
        "very_long_package_name_that_would_exceed_the_database_identifier_limit",
    ] {
        let result = cli(root)
            .args(["new-module", name, "--rev", REV])
            .output()
            .unwrap();
        assert!(!result.status.success(), "unexpectedly created {name}");
    }
    for args in [
        &["new-module", "nested/library", "--rev", "short"][..],
        &["new-module", "nested/library", "--template", "api"],
        &["new-module", "nested/library", "--rev"],
    ] {
        assert!(!cli(root).args(args).output().unwrap().status.success());
    }
    let duplicate = cli(root)
        .env("NUAGES_SOURCE", root)
        .args(["new-module", "nested/library", "--rev", REV])
        .output()
        .unwrap();
    assert!(!duplicate.status.success());
    assert!(!root.join("nested").exists());
    assert_eq!(
        fs::read_to_string(root.join("keep/Cargo.toml")).unwrap(),
        "existing project"
    );
    assert_eq!(
        fs::read_to_string(root.join("module")).unwrap(),
        "existing file"
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}
