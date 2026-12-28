//! Explicit app installation and trusted local commands. The dispatcher
//! consumes a command before constructing the project. HTTP workers do not
//! need the command table or its closures.
use super::{App, Application, Error, Output, Result};
use crate::Check;
use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
};

type Work<'a> = Pin<Box<dyn Future<Output = Result<Output>> + 'a>>;

pub(super) type Handler =
    Box<dyn for<'a> FnOnce(&'a Application, &'a [&'a str]) -> Work<'a> + Send + Sync>;

struct Command {
    params: &'static [&'static str],
    summary: &'static str,
    run: Handler,
}

#[derive(Default)]
pub(crate) struct Extensions {
    modules: BTreeSet<&'static str>,
    commands: BTreeMap<&'static str, Command>,
}

fn identifier(name: &str) -> bool {
    name.split('.').all(|part| {
        part.starts_with(|c: char| c.is_ascii_alphanumeric())
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    })
}

impl App {
    /// Resolve a group of reusable applications before installing any of
    /// them. Dependencies may also name a previously installed module.
    /// Unrelated modules keep their relative declaration order when ready.
    #[track_caller]
    pub fn modules(mut self, modules: impl IntoIterator<Item = AppModule>) -> Self {
        let mut pending: Vec<_> = modules.into_iter().collect();
        let mut known = self.registry.extensions.modules.clone();
        let mut names = known.clone();
        for module in &pending {
            if !identifier(module.name) || !names.insert(module.name) {
                self.reject(
                    Error::Schema(format!(
                        "invalid or duplicate application module {}",
                        module.name
                    )),
                    Check::module(module.name),
                );
            }
        }
        for module in &pending {
            for dependency in &module.requires {
                if !names.contains(dependency) {
                    self.reject(
                        Error::Schema(format!(
                            "module {} requires missing module {dependency}",
                            module.name
                        )),
                        Check::error(
                            "nuages.module.dependency",
                            "Missing module dependency.",
                            "Install every required module in this group or a preceding group.",
                        )
                        .subject(module.name),
                    );
                }
            }
        }
        if self.failure.is_some() {
            return self;
        }
        let mut ordered = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            let Some(index) = pending.iter().position(|m| m.requires.is_subset(&known)) else {
                let mut chain = Vec::new();
                let mut next = pending[0].name;
                while !chain.contains(&next) {
                    chain.push(next);
                    let Some(required) = pending
                        .iter()
                        .find(|m| m.name == next)
                        .and_then(|m| m.requires.difference(&known).next())
                    else {
                        self.reject(Error::Internal, Check::module(next));
                        return self;
                    };
                    next = required;
                }
                chain.push(next);
                self.reject(
                    Error::Schema(format!(
                        "application dependency cycle: {}",
                        chain.join(" -> ")
                    )),
                    Check::error(
                        "nuages.module.cycle",
                        "Application module dependency cycle.",
                        "Remove the circular dependency before installing this group.",
                    )
                    .subject(next),
                );
                return self;
            };
            let module = pending.remove(index);
            known.insert(module.name);
            ordered.push(module);
        }
        for module in ordered {
            if self.failure.is_some() {
                break;
            }
            self = self.module(module.name, module.install);
        }
        self
    }

    /// Install an app's resources, routes, templates, assets, translations or
    /// local commands together, in declaration order. The name identifies the
    /// installation. It does not silently rewrite route names or URL paths.
    #[track_caller]
    pub fn module(mut self, name: &'static str, install: impl FnOnce(Self) -> Self) -> Self {
        if !identifier(name) {
            self.reject(
                Error::Schema("invalid module name".into()),
                Check::module(name),
            );
            return self;
        }
        if !self.registry.extensions.modules.insert(name) {
            self.reject(
                Error::Schema(format!("duplicate module {name}")),
                Check::module(name),
            );
            return self;
        }
        install(self)
    }

    /// Register a trusted local operation for `nuages app <name> [arguments]`.
    /// Each declared parameter accepts one positional argument. Help and
    /// arity checks run before opening the database. Never pass passwords,
    /// tokens or other secrets through process arguments.
    ///
    /// The callback borrows the started application. If the operation acts
    /// for an account, use [Application::command] and check its actor.
    #[track_caller]
    pub fn management<F>(
        self,
        name: &'static str,
        params: &'static [&'static str],
        summary: &'static str,
        handler: F,
    ) -> Self
    where
        F: AsyncFnOnce(&Application, &[&str]) -> Result<()> + Send + Sync + 'static,
    {
        self.register_management(
            name,
            params,
            summary,
            Box::new(move |app, args| {
                Box::pin(async move {
                    handler(app, args).await?;
                    Ok(Output::default())
                })
            }),
        )
    }

    /// Register a local command that returns one serializable result. The
    /// CLI writes it to stdout as JSON after the handler succeeds. Do not
    /// return credentials or other private values. Use [Self::management]
    /// for a command that manages its own interactive or streaming output.
    #[track_caller]
    pub fn management_json<F, T>(
        self,
        name: &'static str,
        params: &'static [&'static str],
        summary: &'static str,
        handler: F,
    ) -> Self
    where
        F: AsyncFnOnce(&Application, &[&str]) -> Result<T> + Send + Sync + 'static,
        T: serde::Serialize + 'static,
    {
        self.register_management(
            name,
            params,
            summary,
            Box::new(move |app, args| {
                Box::pin(async move { Output::json(handler(app, args).await?) })
            }),
        )
    }

    #[track_caller]
    fn register_management(
        mut self,
        name: &'static str,
        params: &'static [&'static str],
        summary: &'static str,
        run: Handler,
    ) -> Self {
        let mut seen = BTreeSet::new();
        if !identifier(name)
            || matches!(
                name,
                "app"
                    | "help"
                    | "new"
                    | "run"
                    | "manage"
                    | "migrations"
                    | "tasks"
                    | "jobs"
                    | "cleanup"
                    | "check"
                    | "describe"
                    | "collectstatic"
                    | "schema"
                    | "inspectdb"
                    | "preview-delete"
            )
            || params
                .iter()
                .any(|param| !identifier(param) || !seen.insert(param))
            || summary.trim().is_empty()
            || summary.chars().any(char::is_control)
        {
            self.reject(
                Error::Schema("invalid or reserved application command".into()),
                Check::error(
                    "nuages.command.definition",
                    "Invalid application command.",
                    "Choose a non-reserved name, distinct parameters and a one-line summary.",
                )
                .subject(name),
            );
            return self;
        }
        let commands = &mut self.registry.extensions.commands;
        if commands.contains_key(name) {
            self.reject(
                Error::Schema(format!("duplicate application command {name}")),
                Check::error(
                    "nuages.command.duplicate",
                    "Duplicate application command.",
                    "Give each management command its own name.",
                )
                .subject(name),
            );
            return self;
        }
        commands.insert(
            name,
            Command {
                params,
                summary,
                run,
            },
        );
        self
    }
}

/// A reusable installer and its prerequisites. Storage is still authored
/// from the host's combined model declarations, with one history per app.
pub struct AppModule {
    name: &'static str,
    requires: BTreeSet<&'static str>,
    install: Box<dyn FnOnce(App) -> App>,
}

impl AppModule {
    pub fn new(name: &'static str, install: impl FnOnce(App) -> App + 'static) -> Self {
        Self {
            name,
            requires: BTreeSet::new(),
            install: Box::new(install),
        }
    }

    pub fn requires(mut self, dependency: &'static str) -> Self {
        self.requires.insert(dependency);
        self
    }
}

impl Command {
    fn usage(&self, name: &str) -> String {
        let mut line = format!("app {name}");
        for param in self.params {
            line.push_str(&format!(" <{param}>"));
        }
        line
    }
}

impl Extensions {
    pub(super) fn contains(&self, name: &str) -> bool {
        self.commands.contains_key(name)
    }

    pub(super) fn help(&self, output: &mut Output) {
        if self.commands.is_empty() {
            output.push("No application commands registered.");
            return;
        }
        output.push("Application commands:");
        for (name, command) in &self.commands {
            output.push(format!("  {}    {}", command.usage(name), command.summary));
        }
    }
}

pub(super) fn run(mut app: App, args: &[&str]) -> Result<Output> {
    if let Some(error) = app.failure.take() {
        return Err(error);
    }
    let table = &mut app.registry.extensions;
    let (name, values) = match args {
        [] | ["--help" | "-h" | "help"] => {
            let mut output = Output::default();
            table.help(&mut output);
            return Ok(output);
        }
        [name, rest @ ..] => (*name, rest),
    };
    let command = table.commands.remove(name).ok_or(Error::Invalid(
        "unknown application command. See app --help",
    ))?;
    if matches!(values, ["--help" | "-h"]) {
        return Ok(Output::line(format!(
            "{}\n{}",
            command.usage(name),
            command.summary
        )));
    }
    if values.len() != command.params.len() || values.iter().any(|s| matches!(*s, "-h" | "--help"))
    {
        return Err(Error::Schema(format!("usage: {}", command.usage(name))));
    }
    super::operator::Operator::Custom(command.run, values).run(app)
}
