//! One atomic InnoDB ALTER per table. Drops leave no object to stamp, so a
//! running v4 step records the fingerprint of everything outside its exact
//! edits. Both legal states are checked against the physical catalog.
use super::super::{
    Schema, Table,
    keys::Key,
    schema::{column_list, ident},
};
use super::{
    Catalog, Dialect, Error, Result, Step, Target, digest,
    plan::{constraint, definition, validate_mysql_keys},
};
use crate::data::Kind;
use serde_json::Value;

struct Index {
    name: String,
    columns: Vec<String>,
    unique: bool,
    // Foreign-key indexes retain their existing comment through RENAME.
    comment: Option<String>,
}

struct Text {
    name: String,
    old: String,
    new: String,
    definition: String,
}

#[derive(Default)]
pub(super) struct Alter {
    pub auto_increment: bool,
    old: Vec<Index>,
    new: Vec<Index>,
    parts: Vec<String>,
    text: Vec<Text>,
}

fn supporting(schema: &Schema, t: &Table, key: &Key) -> Result<Option<String>> {
    if !key.unique {
        for c in t.columns.iter().filter(|c| c.kind.is_ref() && !c.unique) {
            let same = match (schema.scope_pair(t, c)?, key.columns.as_slice()) {
                (Some((scope, _)), [parent, field]) => parent == scope && *field == c.name,
                (None, [field]) => *field == c.name,
                _ => false,
            };
            if same {
                return Ok(Some(constraint(&t.name, &c.name)));
            }
        }
    }
    Ok(None)
}

pub(super) fn compile(
    schema: &Schema,
    before: &Table,
    after: &Table,
    add: &[Key],
    remove: &[Key],
) -> Result<Step> {
    validate_mysql_keys(after)?;
    let mut alter = Alter {
        auto_increment: after.column("id")?.kind == Kind::Key,
        ..Alter::default()
    };
    for (adding, keys) in [(false, remove), (true, add)] {
        for key in keys {
            let columns = column_list(&key.columns);
            let name = after.key_name(if key.unique { "uq" } else { "ix" }, &key.columns);
            let quoted = ident(&name);
            if let Some(implicit) = supporting(schema, after, key)? {
                let (old, new) = if adding {
                    (implicit, name)
                } else {
                    (name, implicit)
                };
                alter
                    .parts
                    .push(format!("RENAME INDEX {} TO {}", ident(&old), ident(&new)));
                let supporting = |name| Index {
                    name,
                    columns: key.columns.clone(),
                    unique: false,
                    comment: None,
                };
                alter.old.push(supporting(old));
                alter.new.push(supporting(new));
                continue;
            }
            // Match the original CREATE TABLE / CREATE INDEX comments exactly
            // so an inverse recovers the predecessor's catalog fingerprint.
            let comment = if key.unique {
                String::new()
            } else {
                let sql = format!(
                    "CREATE INDEX {quoted} ON {} ({columns})",
                    ident(&after.name)
                );
                format!("nuages:{}", digest(sql.as_bytes()))
            };
            let sql = if !adding {
                format!("DROP INDEX {quoted}")
            } else if key.unique {
                format!("ADD CONSTRAINT {quoted} UNIQUE ({columns})")
            } else {
                format!("ADD INDEX {quoted} ({columns}) COMMENT '{comment}'")
            };
            alter.parts.push(sql);
            let indexes = if adding {
                &mut alter.new
            } else {
                &mut alter.old
            };
            indexes.push(Index {
                name,
                columns: key.columns.clone(),
                unique: key.unique,
                comment: Some(comment),
            });
        }
    }
    // The original engine stores unindexed strings as LONGTEXT. Never use
    // prefix indexes; perform the lossless, bounded type change in this ALTER.
    for c in after
        .columns
        .iter()
        .filter(|c| c.kind == Kind::Text && !c.unique)
    {
        let indexed = |t: &Table| {
            t.unique
                .iter()
                .chain(&t.indexes)
                .any(|k| k.contains(&c.name))
        };
        let (was, now) = (indexed(before), indexed(after));
        if was == now {
            continue;
        }
        let n = c.max_len.ok_or(Error::Internal)?;
        let ty = |index| {
            if index {
                format!("varchar({n})")
            } else {
                "longtext".into()
            }
        };
        alter.text.push(Text {
            name: c.name.clone(),
            old: ty(was),
            new: ty(now),
            definition: definition(Dialect::MySql, after, c)?.0,
        });
    }
    Ok(Step {
        sql: alter.statement(&after.name, None)?,
        table: after.name.clone(),
        target: Target::Keys(Box::new(alter)),
        marker: String::new(),
    })
}

impl Alter {
    pub fn statement(&self, table: &str, current: Option<&Catalog>) -> Result<String> {
        let mut clauses = self.parts.clone();
        for c in &self.text {
            let mut clause = format!("MODIFY COLUMN {}", c.definition);
            if let Some(catalog) = current {
                let fact = catalog
                    .0
                    .iter()
                    .find(|f| f.table == table && f.kind == "column" && f.name == c.name)
                    .ok_or(Error::Internal)?;
                if !fact.stamp.is_empty() {
                    if !fact.stamp.starts_with("nuages:")
                        || !fact
                            .stamp
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b':')
                    {
                        return Err(Error::Schema(format!(
                            "unexpected column marker {table}.{}",
                            c.name
                        )));
                    }
                    clause.push_str(&format!(" COMMENT '{}'", fact.stamp));
                }
            }
            clauses.push(clause);
        }
        Ok(format!(
            "ALTER TABLE {} {}",
            ident(table),
            clauses.join(", ")
        ))
    }

    // Every key is either entirely present with the declared shape or entirely
    // absent. Reject partially completed DDL and drift in any other fact.
    pub fn checkpoint(&self, table: &str, catalog: &Catalog) -> Result<(String, bool)> {
        let mut untouched = Vec::new();
        let mut modified = Vec::new();
        let mut supporting = Vec::new();
        let mut original = true;
        let mut changed = true;
        let mut count = 0;
        for f in &catalog.0 {
            if f.table != table {
                untouched.push(std::borrow::Cow::Borrowed(f));
                continue;
            }
            if f.kind == "column"
                && let Some(c) = self.text.iter().find(|c| c.name == f.name)
            {
                let mut meta: Value = serde_json::from_str(&f.detail)?;
                original &= meta[0] == c.old;
                changed &= meta[0] == c.new;
                meta[0] = Value::Null;
                modified.push((&f.name, &f.stamp, meta));
                continue;
            }
            let key = self.old.iter().chain(&self.new).find(|k| {
                k.name == f.name
                    && (f.kind == "index" || k.unique && matches!(f.kind, "constraint" | "member"))
            });
            let Some(key) = key else {
                untouched.push(
                    super::mysql::stable_minimum(f)
                        .map_or(std::borrow::Cow::Borrowed(f), std::borrow::Cow::Owned),
                );
                continue;
            };
            let meta: Value = serde_json::from_str(&f.detail)?;
            if !key.matches(f.kind, &meta, &f.stamp) {
                return Err(Error::Schema(format!(
                    "unexpected MySQL key definition on {table}.{}",
                    f.name
                )));
            }
            if key.comment.is_none() {
                supporting.push((&key.columns, &f.stamp));
            }
            original &= self.old.iter().any(|k| k.name == f.name);
            changed &= self.new.iter().any(|k| k.name == f.name);
            count += 1;
        }
        let expected = |keys: &[Index]| {
            keys.iter()
                .map(|k| {
                    if k.unique {
                        2 * k.columns.len() + 1
                    } else {
                        k.columns.len()
                    }
                })
                .sum::<usize>()
        };
        original &= count == expected(&self.old);
        changed &= count == expected(&self.new);
        if original == changed || modified.len() != self.text.len() {
            return Err(Error::Schema(format!(
                "incomplete index change or schema drift on {table}"
            )));
        }
        supporting.sort();
        let bound = digest(&serde_json::to_vec(&(untouched, modified, supporting))?);
        Ok((bound, changed))
    }
}

impl Index {
    fn matches(&self, kind: &str, meta: &Value, stamp: &str) -> bool {
        let column = |pos: &Value, name: &Value| {
            pos.as_u64()
                .and_then(|n| n.checked_sub(1))
                .and_then(|i| self.columns.get(i as usize))
                .is_some_and(|s| name == s)
        };
        match kind {
            "index" => {
                meta[0] == i64::from(!self.unique)
                    && column(&meta[1], &meta[2])
                    && meta[3] == "A"
                    && meta[4].is_null()
                    && meta[5] == "BTREE"
                    && meta[6] == "YES"
                    && meta[7].is_null()
                    && self.comment.as_ref().is_none_or(|s| s == stamp)
            }
            "constraint" => meta[0] == "UNIQUE" && meta[1] == "YES" && meta[2].is_null(),
            "member" => column(&meta[0], &meta[1]) && meta[2].is_null() && meta[3].is_null(),
            _ => false,
        }
    }
}
