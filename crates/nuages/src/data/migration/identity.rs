//! A storage rename has exactly one source and one destination. Derive every
//! inbound reference from the old snapshot, including self references. The
//! same comparison is used for authoring and replay, without application code.
use super::{Change, Schema};
use crate::{Error, Result};

fn project(before: &Schema, after: &Schema, from: &str, to: &str) -> Result<Schema> {
    let mut expected = before.clone();
    let mut table = expected
        .models
        .remove(from)
        .ok_or_else(|| Error::Schema(format!("no stored model named {from}")))?;
    let destination = after
        .models
        .get(to)
        .ok_or_else(|| Error::Schema(format!("unregistered destination model {to}")))?;
    if expected.models.contains_key(to) {
        return Err(Error::Schema(format!("the model {to} already exists")));
    }
    let old = std::mem::replace(&mut table.name, destination.name.clone());
    let new = &destination.name;
    if old == *new && from == to {
        return Err(Error::Schema(format!(
            "no model or table rename for {from}"
        )));
    }
    if old != *new && old.eq_ignore_ascii_case(new) {
        return Err(Error::Schema(
            "use an intermediate name for a case-only table rename".into(),
        ));
    }
    expected.models.insert(to.to_owned(), table);
    if old != *new {
        for table in expected.models.values_mut() {
            for column in &mut table.columns {
                if column.target.as_ref() == Some(&old) {
                    column.target = Some(new.clone());
                }
            }
        }
    }
    Ok(expected)
}

pub(super) fn requested(
    before: &Schema,
    after: &mut Schema,
    from: &str,
    to: &str,
) -> Result<Vec<Change>> {
    let expected = project(before, after, from, to)?;
    after.align(&expected);
    if expected != *after {
        return Err(Error::Schema(format!(
            "renaming {from} to {to} must preserve every column, relationship and rule. Record unrelated changes separately"
        )));
    }
    Ok(vec![Change::RenameModel {
        from: from.into(),
        to: to.into(),
    }])
}

pub(super) fn replay(before: &Schema, after: &Schema, changes: &[Change]) -> Result<bool> {
    let [Change::RenameModel { from, to }] = changes else {
        return Ok(false);
    };
    Ok(project(before, after, from, to)? == *after)
}

impl super::History {
    // Never infer a rename from equal tables or a transitive path. A dropped
    // and reused name can carry grants for a different model incarnation.
    pub(super) fn grant_rename(&self, from: &str, to: &str) -> Result<(usize, &str)> {
        let (rename, checksum) = self
            .entries
            .iter()
            .find(|(entry, _)| {
                matches!(entry.operations.as_slice(), [Change::RenameModel { from: old, to: new }]
                if old == from && new == to && old != new)
            })
            .ok_or_else(|| {
                Error::Schema(
                    "expected an explicit, direct model rename in migration history".into(),
                )
            })?;
        let mut seen_source = false;
        for (step, _) in &self.entries {
            let source = step.after.models.contains_key(from);
            let destination = step.after.models.contains_key(to);
            let ambiguous = if step.id < rename.id {
                destination || (seen_source && !source)
            } else {
                source || !destination
            };
            if ambiguous {
                return Err(Error::Schema(
                    "model name reused or no longer current. Review these grants manually".into(),
                ));
            }
            seen_source |= source;
        }
        Ok((rename.id, checksum))
    }
}

impl super::Migrations {
    // The full catalog and journal were checked at connection time. Re-read
    // the logical operation and tip on this transaction too. An empty install
    // from a squash may have the same final schema but no such applied step.
    pub(crate) async fn grant_rename_record(
        &self,
        db: &mut crate::db::Conn,
        from: &str,
        to: &str,
        apply: bool,
    ) -> Result<usize> {
        let mut history = self.ready()?;
        let lock = if apply { db.dialect().for_update() } else { "" };
        if let Some(graph) = &history.graph {
            // The logical order of independent apps can differ from their
            // deployed order. Pin this transaction's actual app suffix before
            // resolving either the rename position or the current tip.
            let installed = crate::db::query_as::<(i64, String, String)>(format!(
                "SELECT id, checksum, status FROM nuages_migrations
                 WHERE id > ? ORDER BY id{lock}"
            ))
            .bind(graph.base as i64)
            .fetch_all(&mut *db)
            .await?;
            if installed.iter().any(|(_, _, status)| status != "applied") {
                return Err(Error::Schema(
                    "finish app migrations before moving grants".into(),
                ));
            }
            history = history.bind_apps(
                installed
                    .into_iter()
                    .map(|(id, sum, _)| (id, sum))
                    .collect(),
            )?;
        }
        let (id, checksum) = history.grant_rename(from, to)?;
        let tip = history.previous().ok_or(Error::Internal)?;
        let rows = crate::db::query_as::<(i64, String, String)>(format!(
            "SELECT id, checksum, status FROM nuages_migrations
             WHERE id = ? OR id >= ? ORDER BY id{lock}"
        ))
        .bind(id as i64)
        .bind(tip.id as i64)
        .fetch_all(db)
        .await?;
        if rows.len() != (if id == tip.id { 1 } else { 2 })
            || rows[0].0 != id as i64
            || rows[0].1 != checksum
            || rows.iter().any(|(_, _, status)| status != "applied")
            || !rows
                .last()
                .is_some_and(|(n, sum, _)| *n == tip.id as i64 && *sum == tip.checksum)
        {
            return Err(Error::Schema(
                "the installed history must include the original rename and current head. Do not transfer grants for a skipped or reverted rename".into()
            ));
        }
        Ok(id)
    }
}

// These module rows use the physical table name as part of the owner key.
// Only rewrite the two known module layouts, never arbitrary user SQL,
// immutable audit entries, permission names or application payloads.
pub(super) struct OwnerMove {
    pub table: &'static str,
    pub from: String,
    pub to: String,
    pub probe: String,
    pub update: Option<String>,
}

impl super::Migration {
    pub(super) fn owner_moves(&self, dialect: crate::db::Dialect) -> Vec<OwnerMove> {
        let (from, to) = match self.operations.as_slice() {
            [Change::RenameModel { from, to }] => {
                let from = &self.before.models[from].name;
                let to = &self.after.models[to].name;
                if from == to {
                    return Vec::new();
                }
                (from, to)
            }
            // A table removal never discards attachments or leaves a stale
            // key that could become visible on reusing the physical name.
            [Change::DropTable { model }] => {
                let table = &self.before.models[model].name;
                (table, table)
            }
            _ => return Vec::new(),
        };
        let (target, source) = if dialect == crate::db::Dialect::Postgres {
            ("$1", "$2")
        } else {
            ("?", "?")
        };
        [
            (
                "media",
                "nuages_cover",
                include_str!("../../media/schema.sql"),
            ),
            (
                "attachments",
                "nuages_attachment",
                include_str!("../../attachments/schema.sql"),
            ),
        ]
        .into_iter()
        .filter(|(module, _, sql)| {
            self.before
                .modules
                .get(*module)
                .and_then(super::Module::legacy)
                == Some(sql.trim())
        })
        .map(|(_, table, _)| OwnerMove {
            table,
            from: from.clone(),
            to: to.clone(),
            probe: format!("SELECT 1 FROM {table} WHERE owner_table={target} LIMIT 1"),
            update: (from != to).then(|| {
                format!("UPDATE {table} SET owner_table={target} WHERE owner_table={source}")
            }),
        })
        .collect()
    }
}
