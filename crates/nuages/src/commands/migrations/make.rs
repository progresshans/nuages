//! Parse syntax before consulting registered models or writing any files.
use crate::{
    Error, Result,
    data::{AppMigration, Migrations, Upgrade},
};

pub(in crate::commands) struct Make<'a> {
    app: Option<AppMigration>,
    dry_run: bool,
    review: Option<bool>,
    data: Option<(&'a str, u32)>,
    edits: Vec<Edit<'a>>,
}

enum Edit<'a> {
    Rename(&'a str, &'a str, &'a str),
    RenameModel(&'a str, &'a str),
    ForeignKey(&'a str, &'a str),
    Fill(&'a str, &'a str, &'a str),
    Widen(&'a str, &'a str),
    Nullability(&'a str, &'a str, bool),
    DropColumn(&'a str, &'a str),
    DropTable(&'a str),
}

impl Edit<'_> {
    fn resolve(self, files: &Migrations) -> Result<Upgrade> {
        match self {
            Self::Rename(model, from, to) => files.rename(model, from, to),
            Self::RenameModel(from, to) => files.rename_model(from, to),
            Self::ForeignKey(model, column) => files.foreign_key(model, column),
            Self::Widen(model, field) => files.widen(model, field),
            Self::Fill(model, field, value) => files.fill(model, field, value),
            Self::Nullability(model, field, nullable) => files.nullability(model, field, nullable),
            Self::DropColumn(model, field) => files.drop_column(model, field),
            Self::DropTable(model) => Ok(Upgrade::drop_table(model)),
        }
    }
}

impl<'a> Make<'a> {
    pub(in crate::commands) fn parse(mut args: &[&'a str]) -> Result<Self> {
        let mut dry_run = false;
        let mut review = false;
        let mut json = false;
        let mut app = None;
        let mut node = None;
        let mut dependencies = Vec::new();
        let mut join = false;
        let mut data = None;
        let mut edits = Vec::new();
        while !args.is_empty() {
            match args {
                ["--app", value, rest @ ..] if app.is_none() => {
                    app = Some(*value);
                    args = rest;
                }
                ["--name", value, rest @ ..] if node.is_none() => {
                    node = Some(*value);
                    args = rest;
                }
                ["--depends", value, rest @ ..] => {
                    dependencies.push(value.parse::<crate::data::MigrationId>()?);
                    args = rest;
                }
                ["--join", rest @ ..] if !join => {
                    join = true;
                    args = rest;
                }
                ["--dry-run", rest @ ..] if !dry_run => {
                    dry_run = true;
                    args = rest;
                }
                ["--review", rest @ ..] if !review => {
                    review = true;
                    args = rest;
                }
                ["--json", rest @ ..] if !json => {
                    json = true;
                    args = rest;
                }
                ["--widen", model, field, rest @ ..]
                    if ![model, field]
                        .iter()
                        .any(|s| s.is_empty() || s.starts_with('-')) =>
                {
                    edits.push(Edit::Widen(model, field));
                    args = rest;
                }
                ["--data", name, version, rest @ ..]
                    if data.is_none() && !name.starts_with('-') =>
                {
                    let version = version
                        .parse::<u32>()
                        .ok()
                        .filter(|v| *v > 0)
                        .ok_or(Error::Invalid("expected a positive data migration version"))?;
                    data = Some((*name, version));
                    args = rest;
                }
                ["--fill", model, field, value, rest @ ..]
                    if ![model, field]
                        .iter()
                        .any(|s| s.is_empty() || s.starts_with('-')) =>
                {
                    edits.push(Edit::Fill(model, field, value));
                    args = rest;
                }
                ["--fill", ..] => {
                    return Err(Error::Invalid(
                        "expected --fill <app.Model> <field> <JSON literal>",
                    ));
                }
                ["--nullability", model, field, direction, rest @ ..]
                    if ![model, field]
                        .iter()
                        .any(|s| s.is_empty() || s.starts_with('-'))
                        && matches!(*direction, "required" | "optional") =>
                {
                    edits.push(Edit::Nullability(model, field, *direction == "optional"));
                    args = rest;
                }
                ["--nullability", ..] => {
                    return Err(Error::Invalid(
                        "expected --nullability <app.Model> <field> required|optional",
                    ));
                }
                ["--drop-column", model, field, rest @ ..]
                    if ![model, field]
                        .iter()
                        .any(|s| s.is_empty() || s.starts_with('-')) =>
                {
                    edits.push(Edit::DropColumn(model, field));
                    args = rest;
                }
                ["--drop-table", model, rest @ ..]
                    if !model.is_empty() && !model.starts_with('-') =>
                {
                    edits.push(Edit::DropTable(model));
                    args = rest;
                }
                ["--foreign-key", model, column, rest @ ..]
                    if ![model, column]
                        .iter()
                        .any(|name| name.is_empty() || name.starts_with('-')) =>
                {
                    edits.push(Edit::ForeignKey(model, column));
                    args = rest;
                }
                ["--rename-model", from, to, rest @ ..]
                    if ![from, to]
                        .iter()
                        .any(|s| s.is_empty() || s.starts_with('-')) =>
                {
                    edits.push(Edit::RenameModel(from, to));
                    args = rest;
                }
                ["--rename", model, from, to, rest @ ..]
                    if ![model, from, to]
                        .iter()
                        .any(|name| name.is_empty() || name.starts_with('-')) =>
                {
                    edits.push(Edit::Rename(model, from, to));
                    args = rest;
                }
                _ => {
                    return Err(Error::Invalid(
                        "expected migrations make --dry-run --review [--json] or migrations make [--dry-run] [--widen <app.Model> <field> | --rename <app.Model> <from> <to> ... | --fill <app.Model> <field> <JSON literal> | --nullability <app.Model> <field> required|optional | --foreign-key <app.Model> <physical_column> | --rename-model <old.Model> <new.Model> | --drop-column <app.Model> <old_field> | --drop-table <old.Model> | --data <name> <version>]",
                    ));
                }
            }
        }
        if (json && !review)
            || (review && (!dry_run || join || data.is_some() || !edits.is_empty()))
        {
            return Err(Error::Invalid(
                "use --dry-run --review [--json] before specifying upgrades, data or a join",
            ));
        }
        if data.is_some() && !edits.is_empty() {
            return Err(Error::Invalid(
                "record data changes separately from schema changes",
            ));
        }
        let app = if app.is_some() || node.is_some() || join || !dependencies.is_empty() {
            let (Some(app), Some(name)) = (app, node) else {
                return Err(Error::Invalid(
                    "expected --app APP --name NAME for app migrations",
                ));
            };
            let mut spec = crate::data::AppMigration::new(app, name);
            for dependency in dependencies {
                spec = spec.depends_on(&dependency.app, &dependency.name);
            }

            if join {
                spec = spec.join();
            }
            Some(spec)
        } else {
            None
        };
        Ok(Self {
            review: review.then_some(json),
            app,
            dry_run,
            data,
            edits,
        })
    }

    pub(in crate::commands) fn run(self, migrations: &Migrations) -> Result<String> {
        let automatic = self.review.is_none() && self.data.is_none() && self.edits.is_empty();
        match self.execute(migrations) {
            Err(Error::Schema(reason)) if automatic => Err(Error::Schema(format!(
                "{reason}. For valid history, inspect pending decisions with migrations make --dry-run --review"
            ))),
            result => result,
        }
    }

    fn execute(self, migrations: &Migrations) -> Result<String> {
        let Self {
            review,
            app,
            dry_run,
            data,
            edits,
        } = self;
        if let Some(json) = review {
            let draft = match &app {
                Some(spec) => migrations.review_app_draft(spec)?,
                None => migrations.review_draft()?,
            };
            return if json {
                Ok(serde_json::to_string_pretty(&draft)?)
            } else {
                Ok(super::review::render(&draft, app.is_some()))
            };
        }
        let edits = edits
            .into_iter()
            .map(|edit| edit.resolve(migrations))
            .collect::<Result<Vec<_>>>()?;
        if let Some(mut spec) = app {
            for edit in edits {
                spec = spec.upgrade(edit);
            }
            if let Some((name, version)) = data {
                spec = spec.data(name, version);
            }
            if dry_run {
                return Ok(serde_json::to_string_pretty(
                    &migrations.preview_app(&spec)?,
                )?);
            }
            return Ok(match migrations.make_app(&spec)? {
                Some(path) => format!("Created {}", path.display()),
                None => "No storage changes.".into(),
            });
        }
        if dry_run {
            let preview = match data {
                Some((name, version)) => migrations.preview_data(name, version)?,
                None => migrations.preview_with(&edits)?,
            };
            return Ok(serde_json::to_string_pretty(&preview)?);
        }
        let created = match data {
            Some((name, version)) => migrations.make_data(name, version)?,
            None => migrations.make_with(&edits)?,
        };
        Ok(match created {
            Some(file) => format!("Created {}", file.display()),
            None => "No storage changes.".into(),
        })
    }
}
