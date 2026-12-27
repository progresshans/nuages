//! Generate a standalone path dependency without parsing or editing a host app.
use crate::new::{COMMON, Source, module_manifest, package_name, write_project};
use std::{ffi::OsString, io, path::Path};

pub(super) const USAGE: &str =
    "nuages new-module <directory> [--rev <40-hex-commit> | --registry NAME]";

pub(super) const HELP: &str = "\
nuages new-module <directory> [--rev <40-hex-commit> | --registry NAME]

Create an independent Rust library in a new directory, for example:
  nuages new-module stock-notes

Use NUAGES_SOURCE for a local Nuages checkout or --rev for a reviewed Git
commit, or --registry NAME for the exact CLI version in a configured registry.
Use the same source as the consuming applications. The command
prints registration snippets for HTML and API-only apps and saves them
in the module README. It never changes host files or applies migrations.";

const LIBRARY: &str = include_str!("../templates/module/lib.rs");
const README: &str = include_str!("../templates/module/README.md");
const NOTICE: &str = "\
# Nuages module template

The original generated Rust source comes from the reusable module template
in [Nuages](https://github.com/progresshans/nuages) (crates/nuages-cli/templates/module).
It is available under MIT OR Apache-2.0. This notice and the included
license texts cover the original Nuages template only.
";

// Cargo normalizes hyphens in the library target. The generated Rust path,
// model namespace and SQL table also need a valid, stable identifier.
fn identifier(package: &str) -> io::Result<String> {
    let name = package.replace('-', "_").to_ascii_lowercase();
    let reserved = [
        "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn",
        "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
        "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
        "where", "while", "async", "await", "dyn", "abstract", "become", "box", "do", "final",
        "gen", "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield", "std",
        "core", "alloc",
    ];
    if reserved.contains(&name.as_str()) {
        return Err(io::Error::other(
            "choose a module name usable as a Rust crate identifier",
        ));
    }
    let table = format!("{name}_entry");
    if table.starts_with("nuages_") || table.starts_with("sqlite_") {
        return Err(io::Error::other(
            "choose a module outside the reserved nuages_ and sqlite_ table prefixes",
        ));
    }
    // A portable PostgreSQL identifier includes our generated suffix.
    if table.len() > 63 {
        return Err(io::Error::other(
            "choose a shorter module name so its _entry table fits 63 bytes",
        ));
    }
    Ok(name)
}

fn instructions(package: &str, library: &str) -> String {
    format!(
        r#"## Install in each host

Add one line under `[dependencies]` in the host's `Cargo.toml`.
These paths assume sibling directories. Adjust the relative path if needed.

HTML host

```toml
{package} = {{ path = "../{package}", default-features = false, features = ["html"] }}
```

API-only host

```toml
{package} = {{ path = "../{package}", default-features = false }}
```

In the host's `src/lib.rs`, append this call to the `App` builder in
`app()` after configuring accounts and mounting the host's resources.

```rust
.module("{library}", {library}::install)
```

Run these commands in each application directory.

```sh
nuages check
nuages migrations make --dry-run
nuages migrations make
nuages migrations plan
nuages migrations apply
nuages run
```"#
    )
}

pub(super) fn create(args: &[OsString]) -> io::Result<()> {
    let (directory, selection) = match args {
        [directory] => (directory, None),
        [directory, flag, rev] if flag == "--rev" || flag == "--registry" => {
            (directory, Some((flag.as_os_str(), rev.as_os_str())))
        }
        [flag, rev, directory] if flag == "--rev" || flag == "--registry" => {
            (directory, Some((flag.as_os_str(), rev.as_os_str())))
        }
        _ => return Err(io::Error::other(USAGE)),
    };
    let destination = Path::new(directory);
    let package = package_name(destination)?;
    let library = identifier(package)?;
    let source = Source::resolve(selection)?;
    let slug = package.to_ascii_lowercase();
    let steps = instructions(package, &library);
    let code = LIBRARY
        .replace("__MODULE__", &library)
        .replace("__SLUG__", &slug);
    let readme = README
        .replace("__MODULE__", &library)
        .replace("__SLUG__", &slug)
        .replace("__INSTALL__", &steps)
        .replacen("__PACKAGE__", package, 1);
    let mut files = vec![
        ("src/lib.rs", code.as_str()),
        ("README.md", readme.as_str()),
        ("licenses/nuages/NOTICE.md", NOTICE),
    ];
    files.extend_from_slice(COMMON);
    write_project(
        destination,
        package,
        &source,
        &files,
        |dependency| module_manifest(package, &library, dependency),
        false,
    )?;
    println!(
        "Created {} with /api/{slug}/. The host files are unchanged.\n\n{steps}",
        destination.display()
    );
    Ok(())
}
