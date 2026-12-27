//! Supervise exactly one application and at most one build. A source edit
//! never starts a worker, applies a migration, or invokes a second cargo run.
mod process;
#[cfg(test)]
mod tests;
use process::Group;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, Seek},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};
use tokio::{
    signal::unix::{SignalKind, signal},
    time::sleep,
};

pub fn run(root: PathBuf) -> io::Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut interrupt = signal(SignalKind::interrupt())?;
            let mut terminate = signal(SignalKind::terminate())?;
            let mut hangup = signal(SignalKind::hangup())?;
            let mut server = None;
            let result = tokio::select! {
                biased;
                _ = interrupt.recv() => Ok(()),
                _ = terminate.recv() => Ok(()),
                _ = hangup.recv() => Ok(()),
                result = watch(&root, &mut server) => result,
            };
            if let Some(child) = server {
                child.stop().await?;
            }
            result
        })
}

struct Project {
    package: String,
    binary: String,
    entry: PathBuf,
    target: PathBuf,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn text<'a>(value: &'a Value, key: &str) -> io::Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| invalid("incomplete Cargo metadata"))
}

impl Project {
    fn select(root: &Path, metadata: &Value) -> io::Result<Self> {
        let manifest = root.join("Cargo.toml");
        let package = metadata["packages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| {
                p["manifest_path"]
                    .as_str()
                    .is_some_and(|name| Path::new(name) == manifest)
            })
            .ok_or_else(|| invalid("run nuages dev inside a Cargo application package"))?;
        let selected = package["default_run"].as_str();
        let mut binaries = package["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|target| {
                target["kind"][0] == "bin" && selected.is_none_or(|name| target["name"] == name)
            });
        let app = binaries
            .next()
            .ok_or_else(|| invalid("the current package needs a runnable binary"))?;
        if binaries.next().is_some() {
            return Err(invalid(
                "set package.default-run in Cargo.toml to select the application binary",
            ));
        }
        Ok(Self {
            package: text(package, "id")?.into(),
            binary: text(app, "name")?.into(),
            entry: text(app, "src_path")?.into(),
            target: text(metadata, "target_directory")?.into(),
        })
    }

    async fn discover(root: &Path) -> io::Result<Self> {
        let metadata = cargo(&["metadata", "--no-deps", "--format-version", "1"]).await?;
        Self::select(root, &serde_json::from_reader(metadata)?)
    }

    async fn build(&self) -> io::Result<PathBuf> {
        let output = cargo(&[
            "build",
            "--bin",
            &self.binary,
            "--message-format=json-render-diagnostics",
        ])
        .await?;
        self.executable(output)
    }

    fn executable(&self, output: impl BufRead) -> io::Result<PathBuf> {
        // Cargo reports the actual executable even for a fresh cached build
        // or a non-default target directory. Ignore dependency artifacts.
        for line in output.lines() {
            let message: Value = serde_json::from_str(&line?)?;
            if message["reason"] == "compiler-artifact"
                && message["package_id"] == self.package
                && message["target"]["kind"][0] == "bin"
                && message["target"]["name"] == self.binary
                && let Some(path) = message["executable"].as_str()
            {
                let path = PathBuf::from(path);
                if path.is_absolute() && path.is_file() {
                    return Ok(path);
                }
            }
        }
        Err(invalid(
            "Cargo did not report an executable for the selected app",
        ))
    }
}

// Capture machine messages in a short-lived anonymous file so neither a
// full pipe nor a blocking read prevents prompt cancellation. Build progress
// and compiler diagnostics still go to the original terminal on stderr.
async fn cargo(args: &[&str]) -> io::Result<BufReader<File>> {
    let mut file = tempfile::tempfile()?;
    let mut command = Command::new("cargo");
    command.args(args).stdout(file.try_clone()?);
    let status = Group::start(&mut command)?.wait().await?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "cargo {} failed ({status})",
            args[0]
        )));
    }
    file.rewind()?;
    Ok(BufReader::new(file))
}

#[derive(PartialEq, Eq)]
struct Stamp(SystemTime, u64, u64);
type Snapshot = BTreeMap<PathBuf, Stamp>;

impl Project {
    fn snapshot(&self, root: &Path) -> io::Result<Snapshot> {
        let mut files = Snapshot::new();
        for name in [
            "Cargo.toml",
            "build.rs",
            "src",
            "templates",
            "assets",
            "static",
        ] {
            self.scan(&root.join(name), &mut files)?;
        }
        if self.entry.starts_with(root) && !files.contains_key(&self.entry) {
            self.scan(&self.entry, &mut files)?;
        }
        Ok(files)
    }

    fn scan(&self, path: &Path, files: &mut Snapshot) -> io::Result<()> {
        if path == self.target {
            return Ok(());
        }
        let meta = match fs::symlink_metadata(path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        };
        if meta.is_dir() {
            let entries = match fs::read_dir(path) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
                result => result?,
            };
            for entry in entries {
                let entry = entry?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.')
                    || name.ends_with('~')
                    || matches!(&*name, "target" | "node_modules" | "dist")
                {
                    continue;
                }
                self.scan(&entry.path(), files)?;
            }
        } else if meta.is_file() {
            files.insert(path.into(), Stamp(meta.modified()?, meta.len(), meta.ino()));
        }
        Ok(())
    }
}

fn targets_changed(root: &Path, before: &Snapshot, after: &Snapshot) -> bool {
    let manifest = root.join("Cargo.toml");
    let bin = root.join("src/bin");
    let main = root.join("src/main.rs");
    let target = |path: &&PathBuf| **path == main || path.starts_with(&bin);
    before.get(&manifest) != after.get(&manifest)
        || !before.keys().filter(target).eq(after.keys().filter(target))
}

async fn watch(root: &Path, server: &mut Option<Group>) -> io::Result<()> {
    let mut project = Project::discover(root).await?;
    let mut source = project.snapshot(root)?;
    let mut rediscover = false;
    loop {
        let result = async {
            if rediscover {
                project = Project::discover(root).await?;
                source = project.snapshot(root)?;
                rediscover = false;
            }
            project.build().await
        }
        .await;
        match result {
            Ok(executable) if source == project.snapshot(root)? => {
                if let Some(old) = server.take() {
                    old.stop().await?;
                }
                eprintln!("nuages dev: starting {} run", executable.display());
                *server = Some(Group::start(
                    Command::new(executable)
                        .arg("run")
                        .env(super::FORWARDED_FROM, root),
                )?);
            }
            Ok(_) => {
                eprintln!("nuages dev: source changed while building, waiting for the latest edit")
            }
            Err(error) => eprintln!("nuages dev: {error}, waiting for another edit"),
        }
        // Wait for two identical samples after a change. Ignore Cargo.lock,
        // migrations and runtime state; recompiling never triggers another
        // round merely because the server wrote data or Cargo updated a lock.
        let mut previous = None;
        loop {
            sleep(Duration::from_millis(200)).await;
            if let Some(running) = server
                && let Some(exit) = running.poll()?
            {
                *server = None;
                eprintln!("nuages dev: server exited ({exit}), waiting for an edit");
            }
            let next = project.snapshot(root)?;
            if next != source && previous.as_ref() == Some(&next) {
                rediscover |= targets_changed(root, &source, &next);
                source = next;
                break;
            }
            previous = Some(next);
        }
    }
}
