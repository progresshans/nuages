//! Offline decision support. A candidate is never a persisted operation.
//! The writer still requires an explicit Upgrade and replays the full diff.
use super::{
    Change, Error, Migration, MigrationChange, Migrations, Result, Schema, Table, identity,
    schema::Column,
    upgrade::{self, Edit},
};
use serde::Serialize;
use std::collections::BTreeSet;

/// Compare declarations with a validated history, without reading live data.
/// If `blocker` is present, the listed changes may require separate files.
/// The review cannot be submitted to the writer or used to authorize a drop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct MigrationDraft {
    /// Changes recognized by the automatic differ. With no blocker this is
    /// the complete list from the regular preview.
    pub automatic: Vec<MigrationChange>,
    /// Possible interpretations, including all matching rename candidates.
    /// Multiple candidates can refer to the same source or destination.
    pub decisions: Vec<MigrationDecision>,
    /// The first reason the ordinary automatic comparison cannot proceed.
    pub blocker: Option<String>,
}

/// JSON literal accepted for existing rows. No value is inferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FillKind {
    Text,
    Integer,
    Boolean,
}

impl FillKind {
    pub(crate) fn literal(self) -> &'static str {
        match self {
            Self::Text => "JSON string",
            Self::Integer => "signed 64-bit integer",
            Self::Boolean => "true or false",
        }
    }
}

/// Questions for the application owner. Names on column decisions are the
/// Rust field names accepted by [super::Upgrade], including for references.
/// Renames are possibilities even when there is only one matching shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
#[non_exhaustive]
pub enum MigrationDecision {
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
    Widen {
        model: String,
        field: String,
        from: usize,
        /// None removes the length limit.
        to: Option<usize>,
    },
    Fill {
        model: String,
        field: String,
        kind: FillKind,
        max_len: Option<usize>,
        minimum: Option<i64>,
        /// Applies only to future inserts. The literal is never exposed.
        has_default: bool,
    },
    /// The registered module was removed or its replacement has no known
    /// version transition. Never include the SQL from either declaration.
    ManualModule { name: String, removed: bool },
    /// This review cannot infer a specific upgrade. Preserve the source
    /// and review the changes and their data requirements explicitly.
    Manual {
        model: String,
        field: Option<String>,
        reason: String,
    },
}

impl Migrations {
    /// Review numbered history without opening a database or writing files.
    /// Invalid declarations and broken history remain errors. Confirm decisions
    /// with [Self::preview_with] before [Self::make_with]. For app histories
    /// use [Self::review_app_draft].
    pub fn review_draft(&self) -> Result<MigrationDraft> {
        let history = self.history()?;
        history.numbered_only()?;
        let mut after = self.schema()?;
        after.align(&history.latest);
        let operations = match after.changes_from(&history.latest) {
            Ok(operations) => operations,
            Err(error) => return MigrationDraft::blocked(&history.latest, &after, error),
        };
        let preview = Self::numbered_draft(history, after, operations, false)?
            .as_ref()
            .map(Migration::as_preview)
            .transpose()?;
        Ok(MigrationDraft::automatic(preview.map(|p| p.changes)))
    }
}

impl MigrationDraft {
    pub(super) fn automatic(changes: Option<Vec<MigrationChange>>) -> Self {
        Self {
            automatic: changes.unwrap_or_default(),
            decisions: Vec::new(),
            blocker: None,
        }
    }

    // Only a comparison of two already validated snapshots can get here.
    // Preserve the planner's diagnostic even for changes we cannot classify.
    pub(super) fn blocked(before: &Schema, after: &Schema, error: Error) -> Result<Self> {
        let Error::Schema(mut reason) = error else {
            return Err(error);
        };
        // A blocked comparison cannot reach the writer's validation.
        // Never advertise conflicting key declarations as automatic work.
        after.check_changed_keys(before)?;
        let mut decisions = Vec::new();
        let mut steps = Vec::new();
        for (name, old) in &before.modules {
            match after.modules.get(name) {
                None => decisions.push(MigrationDecision::ManualModule {
                    name: name.clone(),
                    removed: true,
                }),
                Some(module) if old != module => match module.transition(name, old) {
                    Ok(change) => steps.push(change),
                    Err(Error::Schema(_)) => decisions.push(MigrationDecision::ManualModule {
                        name: name.clone(),
                        removed: false,
                    }),
                    Err(error) => return Err(error),
                },
                _ => {}
            }
        }
        for name in after
            .modules
            .keys()
            .filter(|name| !before.modules.contains_key(*name))
        {
            steps.push(Change::AddModule { name: name.clone() });
        }
        // A new label may still refer to an existing table. Check the old
        // catalog's shared namespace (including module objects and indexes)
        // even when the new column shape prevents an exact rename match.
        let recorded: BTreeSet<_> = before
            .catalog()?
            .into_keys()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        let occupied = |table: &Table| recorded.contains(&table.name.to_ascii_lowercase());
        let mut possible_models = BTreeSet::new();
        let mut moves = BTreeSet::new();
        for (model, old) in &before.models {
            if after
                .models
                .get(model)
                .is_some_and(|new| new.name == old.name)
            {
                continue;
            }
            let count = decisions.len();
            for (to, new) in &after.models {
                // A retained label can only change its own table. Never
                // associate a removed model with a pre-existing destination.
                if (model == to
                    || (!after.models.contains_key(model) && !before.models.contains_key(to)))
                    && (old.name == new.name || !occupied(new))
                    && model_candidate(before, after, model, to)
                {
                    possible_models.insert(to);
                    moves.insert((old.name.as_str(), new.name.as_str()));
                    decisions.push(MigrationDecision::RenameModel {
                        from: model.clone(),
                        to: to.clone(),
                        from_table: old.name.clone(),
                        to_table: new.name.clone(),
                    });
                }
            }
            if decisions.len() == count {
                decisions.push(manual(
                    model,
                    None,
                    "preserve the old model and review its table, references and constraints",
                ));
            }
        }
        for (model, new) in &after.models {
            let Some(old) = before.models.get(model) else {
                if possible_models.contains(model) {
                    continue;
                }
                if occupied(new) {
                    decisions.push(manual(
                        model,
                        None,
                        "the table name is already in use in the recorded schema. Review the existing object and stage any other changes separately",
                    ));
                } else {
                    steps.push(Change::CreateTable {
                        model: model.clone(),
                    });
                }
                continue;
            };
            if old == new || old.name != new.name {
                continue;
            }
            // A model move already covers matching inbound references. Keep
            // separate edits to the same columns visible.
            let mut mapped = old.clone();
            for col in &mut mapped.columns {
                if let Some(from) = col.target.as_deref()
                    && let Ok(target) = new.column(&col.name)
                    && let Some(to) = target.target.as_deref()
                    && moves.contains(&(from, to))
                {
                    col.target.clone_from(&target.target);
                }
            }
            let excluded = review_columns(model, &mapped, new, after, &mut decisions, &mut steps);
            match review_keys(model, &mapped, new, &excluded) {
                Ok(Some(change)) => steps.push(change),
                Ok(None) => {}
                Err(Error::Schema(why)) => decisions.push(manual(model, None, &why)),
                Err(error) => return Err(error),
            }
            if mapped.checks != new.checks {
                steps.push(new.check_change(model, &mapped));
            }
        }
        if !decisions.is_empty()
            && steps.iter().any(|change| {
                matches!(
                    change,
                    Change::AlterKeys { .. } | Change::AlterChecks { .. }
                )
            })
        {
            reason.push_str(". Record key and CHECK changes separately from explicit upgrades");
        }
        Ok(Self {
            automatic: MigrationChange::describe(before, after, &steps)?,
            decisions,
            blocker: Some(reason),
        })
    }
}

// Compare the key declarations as a separate stage. Use the destination
// columns on both sides, retaining the old inline uniqueness flags. This
// keeps an index on a new or altered column visible without proposing that
// a rename should drop and recreate its keys.
fn review_keys(
    model: &str,
    old: &Table,
    new: &Table,
    excluded: &BTreeSet<String>,
) -> Result<Option<Change>> {
    if old.scope != new.scope {
        return Err(Error::Schema(
            "review scope and its dependent keys together".into(),
        ));
    }
    let (mut before, mut after) = (old.clone(), new.clone());
    before.columns.clone_from(&after.columns);
    for col in &mut before.columns {
        if !excluded.contains(&col.name) {
            col.unique = old.columns.iter().any(|c| c.name == col.name && c.unique);
        }
    }
    for table in [&mut before, &mut after] {
        for keys in [&mut table.indexes, &mut table.unique] {
            keys.retain(|key| key.iter().all(|name| !excluded.contains(name)));
        }
        table
            .conditional_unique
            .retain(|key| !excluded.iter().any(|name| key.uses(name)));
    }
    after.key_change(model, &before)
}

fn model_candidate(before: &Schema, after: &Schema, from: &str, to: &str) -> bool {
    if before.models[from].columns.len() != after.models[to].columns.len() {
        return false;
    }
    let Ok(projected) = identity::project(before, after, from, to) else {
        return false;
    };
    let mut aligned = after.clone();
    aligned.align(&projected);
    if projected.models[to] != aligned.models[to] {
        return false;
    }
    // Include incoming references. Two tables with the same columns can
    // represent different roles, distinguished by their dependent models.
    let source = &before.models[from].name;
    before
        .models
        .iter()
        .filter(|(name, _)| *name != from)
        .all(|(name, table)| {
            table
                .columns
                .iter()
                .filter(|c| c.target.as_ref() == Some(source))
                .all(|column| {
                    aligned
                        .models
                        .get(name)
                        .and_then(|t| t.column(&column.name).ok())
                        == projected.models[name].column(&column.name).ok()
                })
        })
}

fn review_columns(
    model: &str,
    old: &Table,
    new: &Table,
    after: &Schema,
    decisions: &mut Vec<MigrationDecision>,
    steps: &mut Vec<Change>,
) -> BTreeSet<String> {
    let added: Vec<_> = new
        .columns
        .iter()
        .filter(|col| !old.columns.iter().any(|c| c.name == col.name))
        .collect();
    let mut excluded = BTreeSet::new();
    for col in &old.columns {
        if let Some(target) = new.columns.iter().find(|c| c.name == col.name) {
            if col == target {
                continue;
            }
            let field = &col.name;
            if let Some(from) = col.max_len
                && !new.conditional_uses(field)
                && !new.checks.iter().any(|check| check.uses(field))
                && upgrade::candidate(
                    model,
                    old,
                    new,
                    Edit::Widen {
                        field: field.clone(),
                    },
                )
                .is_ok()
            {
                decisions.push(MigrationDecision::Widen {
                    model: model.into(),
                    field: field.clone(),
                    from,
                    to: target.max_len,
                });
            } else {
                let mut unique = col.clone();
                unique.unique = target.unique;
                if &unique != target {
                    let reason = if col.default != target.default
                        || col.literal_default != target.literal_default
                    {
                        "review column changes and defaults separately. A default applies to future inserts only"
                    } else if col.max_len != target.max_len {
                        "change the length limit separately, without indexes, unique keys or CHECK constraints on this field"
                    } else {
                        "review changed storage rules and migrate existing values separately"
                    };
                    decisions.push(manual(model, Some(col), reason));
                }
            }
            continue;
        }
        // Missing fields and candidate destinations must not produce
        // independent key removals or additions before the operator decides.
        excluded.insert(col.name.clone());
        let count = decisions.len();
        for target in &added {
            let edit = Edit::Rename {
                from: col.name.clone(),
                to: target.name.clone(),
            };
            if let Ok(mapped) = upgrade::candidate(model, old, new, edit)
                && matching_keys(&mapped, new, &target.name)
            {
                excluded.insert(target.name.clone());
                decisions.push(MigrationDecision::RenameColumn {
                    model: model.into(),
                    from: field_name(col).into(),
                    to: field_name(target).into(),
                });
            }
        }
        if decisions.len() == count {
            decisions.push(manual(
                model,
                Some(col),
                "preserve the missing field until its data and references are reconciled",
            ));
        }
    }
    for col in added {
        if excluded.contains(&col.name) {
            continue;
        }
        if old
            .columns
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(&col.name))
        {
            excluded.insert(col.name.clone());
            decisions.push(manual(
                model,
                Some(col),
                "the column name differs only in case from a recorded column. Use an intermediate name for a rename",
            ));
        } else if let Ok(change) = after.addition(model, new, col) {
            steps.push(change);
        } else if let Some(kind) = upgrade::fill_kind(new, col)
            && !new.conditional_uses(&col.name)
            && !new.checks.iter().any(|check| check.uses(&col.name))
        {
            decisions.push(MigrationDecision::Fill {
                model: model.into(),
                field: col.name.clone(),
                kind,
                max_len: col.max_len,
                minimum: col.min,
                has_default: col.default.is_some() || col.literal_default.is_some(),
            });
        } else {
            let reason = if col.nullable && (col.default.is_some() || col.literal_default.is_some())
            {
                "add the nullable column without a default, then record the default for future inserts separately"
            } else {
                "stage the new column, reconcile values and enforce its constraints separately"
            };
            decisions.push(manual(model, Some(col), reason));
        }
    }
    excluded
}

// Another member of a composite key may also be changing its name.
// Preserve key order, multiplicity and the names of all surviving members.
// The writer checks the complete mapping once the app selects all edits.
fn key_shapes<'a>(
    keys: &'a [Vec<String>],
    other: &Table,
    target: &str,
) -> Vec<Vec<Option<&'a str>>> {
    let mut shapes: Vec<_> = keys
        .iter()
        .filter(|key| key.iter().any(|name| name == target))
        .map(|key| {
            key.iter()
                .map(|name| {
                    other
                        .columns
                        .iter()
                        .any(|c| c.name == *name)
                        .then_some(name.as_str())
                })
                .collect()
        })
        .collect();
    shapes.sort();
    shapes
}

fn matching_keys(mapped: &Table, new: &Table, target: &str) -> bool {
    !new.conditional_uses(target)
        && !new.checks.iter().any(|check| check.uses(target))
        && [
            (&mapped.indexes, &new.indexes),
            (&mapped.unique, &new.unique),
        ]
        .into_iter()
        .all(|(left, right)| key_shapes(left, new, target) == key_shapes(right, mapped, target))
}

fn field_name(col: &Column) -> &str {
    if col.kind.is_ref() {
        col.name.strip_suffix("_id").unwrap_or(&col.name)
    } else {
        &col.name
    }
}

fn manual(model: &str, column: Option<&Column>, reason: &str) -> MigrationDecision {
    MigrationDecision::Manual {
        model: model.into(),
        field: column.map(|col| field_name(col).into()),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests;
