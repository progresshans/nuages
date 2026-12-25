use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

// Cargo packages the targets of these in-crate links. The checkout keeps
// one authoritative copy of Board and of the license texts.
const FILES: &[(&str, &str)] = &[
    ("src/main.rs", include_str!("../templates/board/main.rs")),
    ("src/lib.rs", include_str!("../templates/board/lib.rs")),
    (
        "src/articles.rs",
        include_str!("../templates/board/articles.rs"),
    ),
    ("src/views.rs", include_str!("../templates/board/views.rs")),
    (
        "licenses/nuages/LICENSE-APACHE",
        include_str!("../LICENSE-APACHE"),
    ),
    (
        "licenses/nuages/LICENSE-MIT",
        include_str!("../LICENSE-MIT"),
    ),
    (
        "licenses/nuages/NOTICE.md",
        "\
# Nuages Board template

The original generated Rust source files come from the
Board example in [Nuages](https://github.com/progresshans/nuages) (examples/board).
The example is available under MIT OR Apache-2.0. The corresponding license
texts are included here. This notice covers the Nuages template only.
",
    ),
    (
        ".gitignore",
        "\
/target/
/.local/
.env
.env.*
*.env
!.env.example
!.env.sample
!.env.template
*.sqlite*
*.db
*.db-*
*.key
*.pem
*.p12
*.pfx
*.log
.DS_Store
",
    ),
    (
        "README.md",
        "\
# Board

See Cargo.toml for the Nuages source. If it uses a relative path, keep the
source directory alongside the app or update the path when you move it.
For a Git dependency, use a reviewed commit compatible with this template.
Commit the app's Cargo.lock after resolving dependencies.
Run the following commands from this directory.

```sh
nuages check
nuages migrations make
nuages migrations plan
nuages migrations apply
nuages run
```

After registering a local account, use
`nuages manage staff <username> board.publish` to grant staff access, add the
account to editors and grant publishing permission to the entire group.
Sign in again after the change.

Review and commit the generated migrations with your model changes.
The same commands are available through `cargo run -- <command>`.
For API-only development, append `.api_only()` to the App builder in
`src/lib.rs`. This keeps the same storage and disables the HTML routes.
To omit both HTML and image dependencies, start a fresh project and use
`cargo run --no-default-features --features sqlite -- <command>` from the first migration
onward. Existing image tables are never dropped automatically.

For a server database, enable the `postgres` or `mysql` Cargo feature and
set `DATABASE_URL` in your process. For instance, `cargo run --features
postgres -- migrations plan` shows the target SQL. Use the same feature
selection with `apply` and `run`. Both server drivers verify TLS. Keep
credentials and CA files out of version control.

The original Board template comes with [Nuages notices](licenses/nuages/NOTICE.md).
",
    ),
];

fn checkout(root: &Path) -> Option<PathBuf> {
    if root.as_os_str().is_empty()
        || !root.join("Cargo.toml").is_file()
        || !["nuages", "nuages-derive"].iter().all(|name| {
            let package = root.join("crates").join(name);
            package.join("Cargo.toml").is_file() && package.join("src/lib.rs").is_file()
        })
    {
        return None;
    }
    Some(root.join("crates/nuages"))
}

fn find_runtime(explicit: Option<&Path>, built: &Path, cwd: &Path) -> io::Result<PathBuf> {
    let runtime = match explicit {
        // A bad override must never choose a different checkout silently.
        Some(path) => checkout(path),
        None => checkout(built).or_else(|| cwd.ancestors().find_map(checkout)),
    };
    runtime.ok_or_else(|| io::Error::other(
        "set NUAGES_SOURCE to a checkout or unpacked bundle containing Cargo.toml, crates/nuages and crates/nuages-derive, or use new <directory> --rev <40-hex-commit>",
    ))?.canonicalize()
}

enum Source {
    Directory(PathBuf),
    Revision(String),
}

impl Source {
    fn resolve(rev: Option<&OsStr>) -> io::Result<Self> {
        let explicit = env::var_os("NUAGES_SOURCE").map(PathBuf::from);
        if let Some(rev) = rev {
            if explicit.is_some() {
                return Err(io::Error::other(
                    "choose either --rev or NUAGES_SOURCE, then retry",
                ));
            }
            let rev = rev.to_str().filter(|s| {
                s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit())
            }).ok_or_else(|| io::Error::other(
                "use the full 40-digit hexadecimal commit ID from the Nuages repository for --rev"
            ))?;
            return Ok(Self::Revision(rev.to_ascii_lowercase()));
        }
        let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        find_runtime(explicit.as_deref(), &built, &env::current_dir()?).map(Self::Directory)
    }

    fn dependency(&self, project: &Path) -> io::Result<String> {
        match self {
            Self::Directory(source) => {
                Ok(format!(r#"path = "{}""#, relative_path(project, source)?))
            }
            Self::Revision(commit) => Ok(format!(
                r#"git = "{}", rev = "{commit}", version = "={}""#,
                env!("CARGO_PKG_REPOSITORY"),
                env!("CARGO_PKG_VERSION")
            )),
        }
    }
}

fn check_templates(files: &[(&str, &str)]) -> io::Result<()> {
    // Git with core.symlinks=false writes the relative target as a one-line
    // file. Reject this before creating the project or any parent directory.
    if files.iter().any(|(_, text)| {
        let text = text.trim_end();
        text.starts_with("../") && !text.contains(['\r', '\n'])
    }) {
        return Err(io::Error::other(
            "the Nuages CLI contains unresolved template links. Enable symbolic links (Windows Developer Mode if needed), use `git -c core.symlinks=true clone <repository>`, then reinstall the CLI",
        ));
    }
    Ok(())
}

fn relative_path(project: &Path, source: &Path) -> io::Result<String> {
    let common = project
        .ancestors()
        .find(|p| source.starts_with(p))
        .ok_or_else(|| {
            io::Error::other("create the project on the same drive as the Nuages checkout")
        })?;
    let mut path = PathBuf::new();
    for _ in project.strip_prefix(common).unwrap().components() {
        path.push("..");
    }
    path.push(source.strip_prefix(common).unwrap());
    let text = path
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or_else(|| {
            io::Error::other("the dependency path requires printable UTF-8 characters")
        })?;
    // Escape a TOML basic string, including checkout directories with quotes.
    Ok(text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn package_name(project: &Path) -> io::Result<&str> {
    let invalid = || {
        io::Error::other(
            "choose a Cargo project name starting with a letter and using ASCII letters, digits, '-' or '_'",
        )
    };
    let name = project
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)?;
    if !name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(invalid());
    }
    if matches!(
        name,
        "nuages"
            | "test"
            | "self"
            | "super"
            | "crate"
            | "build"
            | "deps"
            | "examples"
            | "incremental"
    ) {
        return Err(io::Error::other(
            "choose a different project name to avoid a crate or build-directory conflict",
        ));
    }
    Ok(name)
}

fn manifest(name: &str, dependency: &str) -> String {
    format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
rust-version = "1.95"
publish = false

[workspace]

[lib]
name = "board_app"

[features]
default = ["sqlite", "html", "images"]
sqlite = ["nuages/sqlite"]
postgres = ["nuages/postgres"]
mysql = ["nuages/mysql"]
html = ["nuages/html"]
images = ["nuages/images"]

[dependencies]
nuages = {{ {dependency}, default-features = false }}

[profile.dev]
debug = "line-tables-only"
"#
    )
}

pub(super) fn create(destination: &Path, revision: Option<&OsStr>) -> io::Result<()> {
    let name = package_name(destination)?;
    check_templates(FILES)?;
    let source = Source::resolve(revision)?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    // The exact-name temporary directory is created exclusively. Drop removes
    // only this new tree on a failed write. Existing directories never open.
    let project = tempfile::Builder::new()
        .prefix(name)
        .rand_bytes(0)
        .tempdir_in(parent)?;
    let root = project.path();
    let dependency = source.dependency(&root.canonicalize()?)?;
    let manifest = manifest(name, &dependency);
    for (file, text) in FILES
        .iter()
        .copied()
        .chain([("Cargo.toml", manifest.as_str())])
    {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap())?;
        let mut output = fs::File::create_new(file)?;
        output.write_all(text.as_bytes())?;
        output.sync_all()?;
    }
    fs::create_dir(root.join("migrations"))?;
    let _ = project.keep();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_falls_back_to_ancestors_only_for_a_missing_build_checkout() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let workspace = |root: &Path| -> io::Result<PathBuf> {
            fs::create_dir_all(root)?;
            fs::write(root.join("Cargo.toml"), "[workspace]\n")?;
            for name in ["nuages", "nuages-derive"] {
                let dir = root.join("crates").join(name);
                fs::create_dir_all(dir.join("src"))?;
                fs::write(
                    dir.join("Cargo.toml"),
                    format!("[package]\nname = \"{name}\"\n"),
                )?;
                fs::write(dir.join("src/lib.rs"), "")?;
            }
            root.join("crates/nuages").canonicalize()
        };
        let local = tmp.path().join("local");
        let compiled = tmp.path().join("compiled");
        let missing = tmp.path().join("removed");
        let expected = workspace(&local)?;
        let preferred = workspace(&compiled)?;
        let cwd = local.join("crates/nuages/src");
        assert_eq!(find_runtime(None, &missing, &cwd)?, expected);
        assert_eq!(find_runtime(None, &compiled, &cwd)?, preferred);
        assert_eq!(find_runtime(Some(&local), &compiled, &cwd)?, expected);
        assert!(find_runtime(Some(&missing), &compiled, &cwd).is_err());
        assert!(find_runtime(Some(Path::new("")), &compiled, &cwd).is_err());
        Ok(())
    }

    #[test]
    fn unresolved_links_fail_before_an_application_can_be_created() {
        assert!(check_templates(&[("template", "../../source.rs\r\n")]).is_err());
        assert!(check_templates(&[("template", "fn main() {}\n")]).is_ok());
    }
}
