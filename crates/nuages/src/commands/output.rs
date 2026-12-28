//! Keep machine-readable stdout separate from operator diagnostics. Some
//! commands (checks, merge conflicts) deliver a report even on failure.
use super::{Error, Result};
use std::{fmt::Display, io::Write, path::PathBuf};

#[derive(Default)]
pub(super) struct Output {
    stdout: String,
    stderr: String,
    failure: Option<Error>,
}

impl Output {
    pub(super) fn text(value: String) -> Self {
        Self {
            stdout: value,
            ..Self::default()
        }
    }

    pub(super) fn line(value: impl Display) -> Self {
        Self::text(format!("{value}\n"))
    }

    pub(super) fn json(value: impl serde::Serialize) -> Result<Self> {
        Ok(Self::line(serde_json::to_string_pretty(&value)?))
    }

    pub(super) fn files(files: Vec<PathBuf>) -> Self {
        if files.is_empty() {
            return Self::line("No missing changes.");
        }
        let mut result = Self::default();
        for file in files {
            result.push(format!("Created {}", file.display()));
        }
        result
    }

    pub(super) fn push(&mut self, message: impl Display) {
        self.stdout.push_str(&format!("{message}\n"));
    }

    pub(super) fn diagnostic(&mut self, message: impl Display) {
        self.stderr.push_str(&format!("{message}\n"));
    }

    pub(super) fn failed(mut self, error: Error) -> Self {
        self.failure = Some(error);
        self
    }

    pub(super) fn write(self, mut out: impl Write, mut err: impl Write) -> Result<()> {
        err.write_all(self.stderr.as_bytes())?;
        out.write_all(self.stdout.as_bytes())?;
        self.failure.map_or(Ok(()), Err)
    }
}
