use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const FILES: &[(&str, &str)] = &[
    (
        "src/main.rs",
        include_str!("../../../examples/board/src/main.rs"),
    ),
    (
        "src/lib.rs",
        include_str!("../../../examples/board/src/lib.rs"),
    ),
    (
        "src/articles.rs",
        include_str!("../../../examples/board/src/articles.rs"),
    ),
    (
        "src/views.rs",
        include_str!("../../../examples/board/src/views.rs"),
    ),
    (
        "licenses/nuages/LICENSE-APACHE",
        include_str!("../../../LICENSE-APACHE"),
    ),
    (
        "licenses/nuages/LICENSE-MIT",
        include_str!("../../../LICENSE-MIT"),
    ),
    (
        "licenses/nuages/NOTICE.md",
        "\
# Nuages Board template

The original generated Rust source files come from the
[Nuages Board example](https://github.com/progresshans/nuages/tree/main/examples/board).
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

This development app uses a relative path to a local Nuages checkout.
If you move either directory, update the dependency path in Cargo.toml.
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

fn runtime() -> io::Result<PathBuf> {
    let checkout = env::var_os("NUAGES_SOURCE")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let path = checkout.join("crates/nuages");
    if checkout.as_os_str().is_empty()
        || !path.join("Cargo.toml").is_file()
        || !path.join("src/lib.rs").is_file()
    {
        return Err(io::Error::other(
            "set NUAGES_SOURCE to a Nuages checkout containing crates/nuages",
        ));
    }
    path.canonicalize()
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

fn manifest(name: &str, path: &str) -> String {
    format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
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
nuages = {{ path = "{path}", default-features = false }}

[profile.dev]
debug = "line-tables-only"
"#
    )
}

pub(super) fn create(destination: &Path) -> io::Result<()> {
    let name = package_name(destination)?;
    let source = runtime()?;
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
    let path = relative_path(&root.canonicalize()?, &source)?;
    let manifest = manifest(name, &path);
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
