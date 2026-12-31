use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(super) const GITIGNORE: &str = "\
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
";

// Cargo packages the targets of the in-crate links. The checkout keeps
// one authoritative copy of Board and of the license texts.
pub(super) const COMMON: &[(&str, &str)] = &[
    (".gitignore", GITIGNORE),
    (
        "licenses/nuages/LICENSE-APACHE",
        include_str!("../LICENSE-APACHE"),
    ),
    (
        "licenses/nuages/LICENSE-MIT",
        include_str!("../LICENSE-MIT"),
    ),
];

const BOARD: &[(&str, &str)] = &[
    (
        "tests/ownership.rs",
        concat!(
            "#![cfg(feature = \"sqlite\")]\n\nuse board_app::app;\n\nconst LIST: &str = \"/api/articles/\";\n\n",
            include_str!("../templates/ownership.rs")
        ),
    ),
    ("src/main.rs", include_str!("../templates/board/main.rs")),
    ("src/lib.rs", include_str!("../templates/board/lib.rs")),
    (
        "src/articles.rs",
        include_str!("../templates/board/articles.rs"),
    ),
    ("src/views.rs", include_str!("../templates/board/views.rs")),
    ("src/admin.rs", include_str!("../templates/board/admin.rs")),
    (
        "licenses/nuages/NOTICE.md",
        "\
# Nuages Board template

The generated application source comes from the
Board example in [Nuages](https://github.com/progresshans/nuages) (examples/board).
The Board example and Nuages ownership test are available under
MIT OR Apache-2.0. The corresponding license texts are included here.
This notice covers the Nuages template only.
",
    ),
    (
        "README.md",
        concat!(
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

After registering a local account, review who belongs to the editors group.
`nuages manage staff <username> --group editors --grant board.publish` enables
staff status, adds the account to editors and grants publishing permission to the entire group.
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
            include_str!("../templates/testing.md")
        ),
    ),
];

pub(super) const HELP: &str = "\
Usage: nuages new <directory> [--template board|minimal|api] [--rev <40-hex-commit> | --registry NAME]

  board     Board with publishing, staff pages and images (default)
  minimal   Personal notes with HTML pages and a JSON API
  api       Personal notes with only a JSON API, without HTML dependencies

Choose a new directory. Existing paths are never replaced.
Use exactly one source: a local checkout (NUAGES_SOURCE or automatic discovery),
--rev for a reviewed commit or --registry NAME for the exact CLI version.
Registry selection is opt-in. Check availability before using crates-io.
Generation never fetches dependencies.

  nuages new my-board
  nuages new notes --template minimal
  nuages new notes-api --template api --rev <40-hex-commit>";

#[derive(Clone, Copy)]
enum Template {
    Board,
    Minimal,
    Api,
}

impl Template {
    fn parse(value: &OsStr) -> io::Result<Self> {
        match value.to_str() {
            Some("board") => Ok(Self::Board),
            Some("minimal") => Ok(Self::Minimal),
            Some("api") => Ok(Self::Api),
            _ => Err(io::Error::other("choose --template board, minimal or api")),
        }
    }

    fn files(self) -> Vec<(&'static str, &'static str)> {
        let mut files = COMMON.to_vec();
        let (source, readme) = match self {
            Self::Board => {
                files.extend_from_slice(BOARD);
                return files;
            }
            Self::Minimal => (
                include_str!("../templates/notes/minimal.rs"),
                concat!(
                    include_str!("../templates/notes/README.md"),
                    include_str!("../templates/notes/html.md"),
                    include_str!("../templates/testing.md")
                ),
            ),
            Self::Api => (
                include_str!("../templates/notes/api.rs"),
                concat!(
                    include_str!("../templates/notes/README.md"),
                    include_str!("../templates/notes/api.md"),
                    include_str!("../templates/testing.md")
                ),
            ),
        };
        if matches!(self, Self::Minimal) {
            files.push(("src/admin.rs", include_str!("../templates/notes/admin.rs")));
        }
        files.extend([
            ("src/models.rs",include_str!("../templates/notes/model.rs")),
            ("src/routes.rs",include_str!("../templates/notes/routes.rs")),
            ("tests/ownership.rs", concat!(
                "#![cfg(feature = \"sqlite\")]\n\nuse notes_app::app;\n\nconst LIST: &str = \"/api/notes/\";\n\n",
                include_str!("../templates/ownership.rs")
            )),
            ("src/main.rs", include_str!("../templates/notes/main.rs")),
            ("src/lib.rs", source),
            ("README.md", readme),
            (
                "licenses/nuages/NOTICE.md",
                include_str!("../templates/notes/NOTICE.md"),
            ),
        ]);
        files
    }
}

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

pub(super) enum Source {
    Directory(PathBuf),
    Revision(String),
    Registry(String),
}

impl Source {
    pub(super) fn resolve(selection: Option<(&OsStr, &OsStr)>) -> io::Result<Self> {
        let explicit = env::var_os("NUAGES_SOURCE").map(PathBuf::from);
        if let Some((flag, value)) = selection {
            if explicit.is_some() {
                return Err(io::Error::other(
                    "choose one of --rev, --registry or NUAGES_SOURCE, then retry",
                ));
            }
            if flag == "--registry" {
                // A configured Cargo registry name, never a URL, a directory
                // or a credential. Do not try to access the registry here.
                let name = value.to_str().filter(|s| {
                    !s.is_empty()
                        && !s.starts_with('-')
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                }).ok_or_else(|| io::Error::other(
                    "pass a Cargo registry name (letters, digits, hyphens, underscores) or crates-io"
                ))?;
                return Ok(Self::Registry(name.to_owned()));
            }
            if flag != "--rev" {
                return Err(io::Error::other("expected --rev or --registry"));
            }
            let rev = value.to_str().filter(|s| {
                s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit())
            }).ok_or_else(|| io::Error::other(
                "use the full 40-digit hexadecimal commit ID from the Nuages repository for --rev"
            ))?;
            return Ok(Self::Revision(rev.to_ascii_lowercase()));
        }
        let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        find_runtime(explicit.as_deref(), &built, &env::current_dir()?).map(Self::Directory)
    }

    pub(super) fn dependency(&self, project: &Path) -> io::Result<String> {
        match self {
            Self::Directory(source) => {
                Ok(format!(r#"path = "{}""#, relative_path(project, source)?))
            }
            Self::Registry(name) => {
                let version = env!("CARGO_PKG_VERSION");
                if name == "crates-io" {
                    Ok(format!(r#"version = "={version}""#))
                } else {
                    Ok(format!(r#"version = "={version}", registry = "{name}""#))
                }
            }
            Self::Revision(commit) => Ok(format!(
                r#"git = "{}", rev = "{commit}", version = "={}""#,
                env!("CARGO_PKG_REPOSITORY"),
                env!("CARGO_PKG_VERSION")
            )),
        }
    }
}

pub(super) fn check_templates(files: &[(&str, &str)]) -> io::Result<()> {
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

pub(super) fn package_name(project: &Path) -> io::Result<&str> {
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

enum Target<'a> {
    Application(Template),
    Module(&'a str),
}

pub(super) fn module_manifest(name: &str, library: &str, dependency: &str) -> String {
    manifest(name, dependency, Target::Module(library))
}

fn manifest(name: &str, dependency: &str, target: Target<'_>) -> String {
    let binary = match target {
        Target::Application(_) => format!("default-run = \"{name}\"\n"),
        Target::Module(_) => String::new(),
    };
    let tests = match target {
        Target::Application(_) => {
            r#"
[dev-dependencies]
serde_json = "1"
tokio = { version = "1", features = ["macros", "rt"] }
"#
        }
        Target::Module(_) => "",
    };
    let (template, library, defaults, extra, features) = match target {
        Target::Application(Template::Board) => (
            "board",
            "board_app",
            r#"["sqlite", "html", "images"]"#,
            "html = [\"nuages/html\"]\nimages = [\"nuages/images\"]\n",
            "",
        ),
        // The minimal application always registers pages. Keeping HTML on the
        // dependency also supports selecting a server DB without SQLite.
        Target::Application(Template::Minimal) => (
            "minimal",
            "notes_app",
            r#"["sqlite"]"#,
            "",
            r#", features = ["html"]"#,
        ),
        Target::Application(Template::Api) => ("api", "notes_app", r#"["sqlite"]"#, "", ""),
        Target::Module(library) => (
            "module",
            library,
            r#"["sqlite"]"#,
            "html = [\"nuages/html\"]\n",
            "",
        ),
    };
    format!(
        r#"[package]
name = "{name}"
{binary}version = "0.1.0"
edition = "2024"
rust-version = "{rust}"
publish = false

[package.metadata.nuages]
template = "{template}"

[workspace]

[lib]
name = "{library}"

[features]
default = {defaults}
sqlite = ["nuages/sqlite"]
postgres = ["nuages/postgres"]
mysql = ["nuages/mysql"]
{extra}
[dependencies]
nuages = {{ {dependency}, default-features = false{features} }}
{tests}
[profile.dev]
debug = "line-tables-only"
"#,
        rust = env!("CARGO_PKG_RUST_VERSION"),
    )
}

pub(super) fn create(args: &[OsString]) -> io::Result<&Path> {
    let mut destination = None;
    let mut selection = None;
    let mut template = None;
    let mut args = args.iter();
    let usage = || io::Error::other(HELP);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--template") if template.is_none() => {
                template = Some(Template::parse(args.next().ok_or_else(usage)?)?);
            }
            Some("--rev" | "--registry") if selection.is_none() => {
                selection = Some((arg.as_os_str(), args.next().ok_or_else(usage)?.as_os_str()));
            }
            Some(option) if option.starts_with('-') => return Err(usage()),
            _ if destination.is_none() => destination = Some(Path::new(arg)),
            _ => return Err(usage()),
        }
    }
    let destination = destination.ok_or_else(usage)?;
    let name = package_name(destination)?;
    let source = Source::resolve(selection)?;
    let template = template.unwrap_or(Template::Board);
    write_project(
        destination,
        name,
        &source,
        &template.files(),
        |dependency| manifest(name, dependency, Target::Application(template)),
        true,
    )?;
    Ok(destination)
}

pub(super) fn write_project(
    destination: &Path,
    name: &str,
    source: &Source,
    files: &[(&str, &str)],
    manifest: impl FnOnce(&str) -> String,
    migrations: bool,
) -> io::Result<()> {
    check_templates(files)?;
    if package_name(destination)? != name
        || files.iter().any(|(file, _)| {
            Path::new(file)
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        })
    {
        return Err(io::Error::other(
            "project files must stay within the new directory",
        ));
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // Track only parents we actually created. A failure must not remove a
    // preexisting directory or a concurrent writer's unrelated files.
    let missing: Vec<_> = parent
        .ancestors()
        .take_while(|p| !p.as_os_str().is_empty() && !p.is_dir())
        .collect();
    let mut created = Vec::new();
    let result = (|| {
        for dir in missing.into_iter().rev() {
            match fs::create_dir(dir) {
                Ok(()) => created.push(dir),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => {}
                Err(e) => return Err(e),
            }
        }
        // Use an exclusive, exact-name temporary directory. Drop cleans up
        // this application's files on error and never opens an existing path.
        let project = tempfile::Builder::new()
            .prefix(name)
            .rand_bytes(0)
            .tempdir_in(parent)?;
        let root = project.path();
        let dependency = source.dependency(&root.canonicalize()?)?;
        let manifest = manifest(&dependency);
        for (file, text) in files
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
        if migrations {
            fs::create_dir(root.join("migrations"))?;
        }
        let _ = project.keep();
        Ok(())
    })();
    if result.is_err() {
        for dir in created.into_iter().rev() {
            let _ = fs::remove_dir(dir);
        }
    }
    result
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
    fn failed_writes_remove_only_new_directories() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let keep = tmp.path().join("keep");
        fs::write(&keep, "existing")?;
        let source = Source::Revision("f".repeat(40));
        let path = tmp.path().join("nested/inside/site");
        // The second exclusive write fails after the first source file has
        // been fully written, exercising the cleanup path without a build.
        let result = write_project(
            &path,
            "site",
            &source,
            &[("src/lib.rs", "first"), ("src/lib.rs", "second")],
            |_| String::new(),
            true,
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(!tmp.path().join("nested").exists());
        assert_eq!(fs::read_to_string(keep)?, "existing");
        Ok(())
    }

    #[test]
    fn unresolved_links_fail_before_an_application_can_be_created() {
        assert!(check_templates(&[("template", "../../source.rs\r\n")]).is_err());
        assert!(check_templates(&[("template", "fn main() {}\n")]).is_ok());
    }
}
