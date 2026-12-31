//! Offline inspection uses the same alignment, replay and diff as apply.
use super::{
    Change, Error, History, Migration, Migrations, Result, Schema, Upgrade, upgrade::Edit,
};
use serde::Serialize;

/// The next logical migration. No module SQL, defaults or fill values are
/// exposed. A preview is informational. Making a file re-reads the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MigrationPreview {
    pub id: usize,
    /// History file format, distinct from the migration number.
    pub version: u32,
    pub reversible: bool,
    pub changes: Vec<MigrationChange>,
}

/// Changes to the stored model, in declaration comparison order. Model names
/// include the application namespace. Column names are physical database names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MigrationChange {
    Data {
        name: String,
        version: u32,
        models: Vec<String>,
        source_hash: Option<String>,
        reversible: bool,
    },
    ConvertColumn {
        name: String,
        version: u32,
        model: String,
        from: String,
        to: String,
        source_hash: Option<String>,
        reversible: bool,
    },
    AddModule {
        name: String,
    },
    UpgradeModule {
        name: String,
        from: u32,
        to: u32,
    },
    DropTable {
        model: String,
        table: String,
    },
    DropColumn {
        model: String,
        table: String,
        column: String,
    },
    CreateTable {
        model: String,
        table: String,
    },
    AddColumn {
        model: String,
        column: String,
    },
    ColumnMetadata {
        model: String,
        column: String,
    },
    AlterKey {
        model: String,
        columns: Vec<String>,
        unique: bool,
        add: bool,
    },
    AlterConditionalUnique {
        model: String,
        columns: Vec<String>,
        predicate: String,
        add: bool,
    },
    AlterCheck {
        model: String,
        name: String,
        add: bool,
    },
    RenameModel {
        from: String,
        to: String,
        from_table: String,
        to_table: String,
    },
    RenameColumn {
        model: String,
        from: String,
        to: String,
    },
    CopyColumn {
        model: String,
        from: String,
        to: String,
    },
    /// A same-column FK change. The two names are physical target tables.
    RetargetForeignKey {
        model: String,
        column: String,
        from: String,
        to: String,
    },
    AlterColumn {
        model: String,
        column: String,
        change: ColumnChange,
    },
}

/// The type of field transformation, without literal data from the history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum ColumnChange {
    Fill,
    AccountUuid,
    ForeignKey,
    Widen,
    Minimum,
    Default,
    Nullability,
    FromUnits,
    ToUnits,
    Narrow,
    Precision,
}

impl Migration {
    pub(super) fn as_preview(&self) -> Result<MigrationPreview> {
        // Include the writer's guard against overlapping keys and unreadable
        // deeply nested CHECK expressions. The bytes never leave this process.
        self.check_for_write()?;
        Ok(MigrationPreview {
            id: self.id,
            version: self.version,
            reversible: self.reversible,
            changes: MigrationChange::describe(&self.before, &self.after, &self.operations)?,
        })
    }
}

impl MigrationChange {
    pub(super) fn describe(
        before: &Schema,
        after: &Schema,
        operations: &[Change],
    ) -> Result<Vec<Self>> {
        use MigrationChange as Summary;
        let mut changes = Vec::new();
        for op in operations.iter().cloned() {
            match op {
                Change::Data {
                    name,
                    version,
                    models,
                    conversion: Some(pair),
                    source_hash,
                    reversible,
                } => changes.push(Summary::ConvertColumn {
                    name,
                    version,
                    model: models.into_iter().next().ok_or(Error::Internal)?,
                    from: pair.from,
                    to: pair.to,
                    source_hash,
                    reversible,
                }),
                Change::Data {
                    name,
                    version,
                    models,
                    conversion: None,
                    source_hash,
                    reversible,
                } => changes.push(Summary::Data {
                    name,
                    version,
                    models,
                    source_hash,
                    reversible,
                }),
                Change::AddModule { name } => changes.push(Summary::AddModule { name }),
                Change::UpgradeModule { name, from, to } => {
                    changes.push(Summary::UpgradeModule { name, from, to })
                }
                Change::RenameModel { from, to } => {
                    changes.push(Summary::RenameModel {
                        from_table: before.models[&from].name.clone(),
                        to_table: after.models[&to].name.clone(),
                        from,
                        to,
                    });
                }
                Change::DropTable { model } => {
                    let table = before.models[&model].name.clone();
                    changes.push(Summary::DropTable { model, table });
                }
                Change::DropColumn { model, column } => {
                    let table = before.models[&model].name.clone();
                    changes.push(Summary::DropColumn {
                        model,
                        table,
                        column,
                    });
                }
                Change::CreateTable { model } => {
                    let table = after.models[&model].name.clone();
                    changes.push(Summary::CreateTable { model, table });
                }
                Change::ColumnMetadata { model, column } => {
                    changes.push(Summary::ColumnMetadata { model, column })
                }
                Change::AddColumn { model, column } => {
                    changes.push(Summary::AddColumn { model, column })
                }
                Change::AlterKeys { model, add, remove } => {
                    for (add, keys) in [(false, remove), (true, add)] {
                        for key in keys {
                            if let Some(predicate) = key.predicate {
                                changes.push(Summary::AlterConditionalUnique {
                                    model: model.clone(),
                                    columns: key.columns,
                                    predicate: predicate.sql(),
                                    add,
                                });
                                continue;
                            }
                            changes.push(Summary::AlterKey {
                                model: model.clone(),
                                columns: key.columns,
                                unique: key.unique,
                                add,
                            });
                        }
                    }
                }
                Change::AlterChecks { model, add, remove } => {
                    let table = &after.models[&model];
                    for (add, checks) in [(false, remove), (true, add)] {
                        for check in checks {
                            changes.push(Summary::AlterCheck {
                                model: model.clone(),
                                name: check.name(table),
                                add,
                            });
                        }
                    }
                }
                Change::Transform { model, edits } => {
                    for edit in edits {
                        let change = |change| Summary::AlterColumn {
                            model: model.clone(),
                            column: edit.destination().into(),
                            change,
                        };
                        changes.push(match edit {
                            Edit::Rename { from, to } => Summary::RenameColumn {
                                model: model.clone(),
                                from,
                                to,
                            },
                            Edit::Copy { from, to } => Summary::CopyColumn {
                                model: model.clone(),
                                from,
                                to,
                            },
                            Edit::Fill { .. }
                            | Edit::FillBool { .. }
                            | Edit::FillInteger { .. } => change(ColumnChange::Fill),
                            Edit::AccountUuid { .. } => change(ColumnChange::AccountUuid),
                            Edit::ForeignKey { ref column } => {
                                let old = before.models[&model].column(column)?;
                                let new = after.models[&model].column(column)?;
                                match (&old.target, &new.target) {
                                    (Some(from), Some(to)) => Summary::RetargetForeignKey {
                                        model: model.clone(),
                                        column: column.clone(),
                                        from: from.clone(),
                                        to: to.clone(),
                                    },
                                    _ => change(ColumnChange::ForeignKey),
                                }
                            }
                            Edit::Widen { .. } => change(ColumnChange::Widen),
                            Edit::Narrow { .. } => change(ColumnChange::Narrow),
                            Edit::Precision { .. } => change(ColumnChange::Precision),
                            Edit::Minimum { .. } => change(ColumnChange::Minimum),
                            Edit::BoolDefault { .. } | Edit::LiteralDefault { .. } => {
                                change(ColumnChange::Default)
                            }
                            Edit::Nullability { .. } => change(ColumnChange::Nullability),
                            Edit::FromUnits { .. } => change(ColumnChange::FromUnits),
                            Edit::ToUnits { .. } => change(ColumnChange::ToUnits),
                        });
                    }
                }
            }
        }
        Ok(changes)
    }
}

impl Migrations {
    /// Preview [Self::make] without touching a database or writing files.
    /// Returns None if no storage change is pending.
    pub fn preview(&self) -> Result<Option<MigrationPreview>> {
        self.preview_with(&[])
    }

    /// Preview [Self::make_with] with the same explicit transformations.
    pub fn preview_with(&self, upgrades: &[Upgrade]) -> Result<Option<MigrationPreview>> {
        self.draft(upgrades)?
            .as_ref()
            .map(Migration::as_preview)
            .transpose()
    }

    /// Verify the local history chain and check that its final storage schema
    /// matches the registered declarations. Never writes a file or opens a DB.
    /// This does not verify installed migrations or the live schema.
    pub fn check_history(&self) -> Result<()> {
        self.ready().map(drop)
    }
}

pub(super) fn unrecorded(history: &History, steps: &[Change]) -> Error {
    let base = match history.entries.last() {
        Some(_) if history.graph.is_some() => "after the recorded app migrations".into(),
        Some((entry, _)) => format!("after {:06}.json", entry.id),
        None => "with no migration files".into(),
    };
    // Name the affected objects without printing module SQL or default values.
    let changes = steps
        .iter()
        .map(|step| match step {
            Change::Data { name, version, .. } => format!("data migration {name} v{version}"),
            Change::AddModule { name } => format!("module {name}"),
            Change::UpgradeModule { name, from, to } => format!("module {name} v{from} to v{to}"),
            Change::CreateTable { model } => format!("model {model}"),
            Change::DropTable { model } => format!("remove model {model}"),
            Change::DropColumn { model, column } => format!("remove column {model}.{column}"),
            Change::ColumnMetadata { model, column } => format!("metadata for {model}.{column}"),
            Change::AddColumn { model, column } => format!("column {model}.{column}"),
            Change::AlterKeys { model, .. } => format!("keys on {model}"),
            Change::AlterChecks { model, .. } => format!("checks on {model}"),
            Change::RenameModel { from, to } => format!("rename {from} to {to}"),
            Change::Transform { model, .. } => format!("transformation of {model}"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let command = if history.graph.is_some() {
        "migrations make --app APP --name NAME"
    } else {
        "migrations make"
    };
    Error::Schema(format!(
        "unrecorded storage changes {base}: {changes}. Review the declarations and run {command}"
    ))
}
