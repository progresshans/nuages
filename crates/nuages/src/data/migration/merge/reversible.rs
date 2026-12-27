//! The applied local prefix stays intact. Rebase exactly one incoming
//! constraint batch and let the ordinary differ reconstruct its inverse.
use super::super::{CheckExpr, keys::Key};
use super::{Change, Error, Migration, Result, Schema, Table, conflict};

// A single-column model UNIQUE and #[column(unique)] have different DDL
// and restoration identities, even though both name the same key columns.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule<'a> {
    ColumnUnique(&'a str),
    Key(&'a Key),
    Check(&'a CheckExpr),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Action<'a> {
    model: &'a str,
    rule: Rule<'a>,
    add: bool,
}

fn actions(entry: &Migration) -> Result<Vec<Action<'_>>> {
    let mut result = Vec::new();
    for op in &entry.operations {
        match op {
            Change::AlterKeys { model, add, remove } => {
                for (add, keys) in [(false, remove), (true, add)] {
                    let schema = if add { &entry.after } else { &entry.before };
                    for key in keys {
                        let rule = if key.table_unique()
                            && let [field] = key.columns.as_slice()
                            && schema.models[model].column(field)?.unique
                        {
                            Rule::ColumnUnique(field)
                        } else {
                            Rule::Key(key)
                        };
                        result.push(Action { model, rule, add });
                    }
                }
            }
            Change::AlterChecks { model, add, remove } => {
                for (add, checks) in [(false, remove), (true, add)] {
                    for check in checks {
                        result.push(Action {
                            model,
                            rule: Rule::Check(check),
                            add,
                        });
                    }
                }
            }
            _ => return Err(Error::Internal),
        }
    }
    Ok(result)
}

impl Action<'_> {
    fn describe(self) -> String {
        let verb = if self.add { "Add" } else { "Remove" };
        let model = self.model;
        match self.rule {
            Rule::ColumnUnique(field) => format!("{verb} column UNIQUE {model}.{field}"),
            Rule::Key(key) => {
                let kind = if key.unique { "UNIQUE" } else { "INDEX" };
                let when = key
                    .predicate
                    .as_ref()
                    .map(|p| format!(" WHERE {}", p.sql()))
                    .unwrap_or_default();
                format!("{verb} {model} {kind}({}){when}", key.columns.join(", "))
            }
            Rule::Check(check) => format!("{verb} {model} CHECK {}", check.sql()),
        }
    }

    fn uses(self, column: &str) -> bool {
        match self.rule {
            Rule::ColumnUnique(name) => name == column,
            Rule::Key(key) => {
                key.columns.iter().any(|name| name == column)
                    || key.predicate.as_ref().is_some_and(|rule| rule.uses(column))
            }
            Rule::Check(check) => check.uses(column),
        }
    }

    fn independent(
        self,
        side: &str,
        id: usize,
        previous: &[(usize, Action<'_>)],
        table: &Table,
    ) -> Result<()> {
        for (earlier, change) in previous {
            if self.model == change.model
                && let Some(field) = table
                    .columns
                    .iter()
                    .find(|c| self.uses(&c.name) && change.uses(&c.name))
            {
                return Err(conflict(
                    &format!("{}.{}", self.model, field.name),
                    &format!(
                        "Local {earlier:06} ({}) and {side} {id:06} ({}) depend on the same column. Keep the applied sequence, resolve the shared rule first, then record the remaining changes separately",
                        change.describe(),
                        self.describe()
                    ),
                ));
            }
        }
        Ok(())
    }

    fn apply(self, table: &mut Table) -> Result<()> {
        fn update<T: Clone + Ord>(items: &mut Vec<T>, item: &T, add: bool) -> Result<()> {
            match (items.binary_search(item), add) {
                (Ok(at), false) => {
                    items.remove(at);
                }
                (Err(at), true) => items.insert(at, item.clone()),
                _ => {
                    return Err(Error::Schema(
                        "inconsistent constraint order in migration history".into(),
                    ));
                }
            }
            Ok(())
        }
        match self.rule {
            Rule::ColumnUnique(name) => {
                let column = table
                    .columns
                    .iter_mut()
                    .find(|c| c.name == name)
                    .ok_or(Error::Internal)?;
                column.unique = self.add;
                Ok(())
            }
            Rule::Key(key) => {
                if let Some(predicate) = &key.predicate {
                    let item = super::super::keys::ConditionalKey {
                        columns: key.columns.clone(),
                        predicate: predicate.clone(),
                    };
                    return update(&mut table.conditional_unique, &item, self.add);
                }
                let keys = if key.unique {
                    &mut table.unique
                } else {
                    &mut table.indexes
                };
                update(keys, &key.columns, self.add)
            }
            Rule::Check(check) => update(&mut table.checks, check, self.add),
        }
    }
}

// An incoming sequence can keep independent constraints in separate files.
// If a rule depends on a previous rule on the same column, collapsing a
// duplicated prefix would lose that ordering. Require manual reconciliation.
pub(super) fn independent_sequence(entries: &[(Migration, String)]) -> Result<()> {
    let mut earlier = Vec::new();
    for (entry, _) in entries.iter().filter(|(entry, _)| entry.reversible) {
        let changes = actions(entry)?;
        for change in &changes {
            let table = entry
                .after
                .models
                .get(change.model)
                .ok_or(Error::Internal)?;
            change.independent("Incoming", entry.id, &earlier, table)?;
        }
        earlier.extend(changes.into_iter().map(|action| (entry.id, action)));
    }
    Ok(())
}

pub(super) fn combine(
    local: &[(Migration, String)],
    incoming: &Migration,
    union: &mut Schema,
) -> Result<()> {
    let mut retained = Vec::new();
    for (entry, _) in local {
        if !entry.reversible {
            // A new module can install an index or FK against the changed
            // table. Its static SQL has no column dependency metadata.
            if let Some(Change::AddModule { name }) = entry
                .operations
                .iter()
                .find(|change| matches!(change, Change::AddModule { .. }))
            {
                return Err(conflict(
                    &format!("Local {:06} module {name}", entry.id),
                    "review module dependencies first, then record the incoming constraints separately on top of the installed module",
                ));
            }
            continue;
        }
        let changes = actions(entry)?;
        // Compare across files only. Within an original file a replacement
        // can legitimately drop and add rules on the same field together.
        for change in &changes {
            let table = union.models.get(change.model).ok_or(Error::Internal)?;
            change.independent("Local", entry.id, &retained, table)?;
        }
        retained.extend(changes.into_iter().map(|change| (entry.id, change)));
    }

    for change in actions(incoming)? {
        if retained.iter().any(|(_, applied)| *applied == change) {
            continue;
        }
        let table = union.models.get_mut(change.model).ok_or(Error::Internal)?;
        change.independent("Incoming", incoming.id, &retained, table)?;
        change.apply(table)?;
    }
    Ok(())
}

pub(super) fn require_additions(entries: &[(Migration, String)], side: &str) -> Result<()> {
    if let Some((entry, _)) = entries.iter().find(|(m, _)| m.reversible) {
        let rule = actions(entry)?.first().ok_or(Error::Internal)?.describe();
        return Err(conflict(
            &format!("{side} {:06} ({rule})", entry.id),
            "keep the applied local history and record the other branch one migration at a time. Only a single incoming key or CHECK file can be rebased",
        ));
    }
    Ok(())
}

pub(super) fn preview(file: &Migration, output: &mut String) -> Result<()> {
    let local = file.parent.as_ref().ok_or(Error::Internal)?;
    output.push_str(&format!(
        "  Reversible v{} change. Revert restores local {:06}.\n",
        file.version, local.id
    ));
    for change in actions(file)? {
        output.push_str(&format!("  {}\n", change.describe()));
    }
    Ok(())
}
