//! One atomic InnoDB ALTER per table. Drops leave no object to stamp, so a
//! running reversible step records the fingerprint of everything outside its exact
//! edits. Both legal states are checked against the physical catalog.
use super::super::{
    CheckExpr, Schema, Table,
    keys::Key,
    schema::{column_list, ident},
};
use super::{
    Catalog, Dialect, Error, Result, Step, Target, digest,
    plan::{column_definition, constraint, validate_mysql_keys},
};
use crate::data::Kind;
use serde_json::Value;
use std::collections::BTreeMap;

mod guards;

// Check the whole batch before starting its journal. A later table
// must not hit the comment limit after an earlier implicit commit.
pub(super) fn validate_guards(steps: &[Step], catalog: &Catalog) -> Result<()> {
    for step in steps {
        if let Target::Keys(alter) = &step.target
            && let Some(source) = &alter.guards
        {
            source.capture(&step.table, catalog)?;
        }
    }
    Ok(())
}

/// InnoDB keeps an index's original comment when renaming it, and when
/// dropping just the FK. Replay the actual physical steps, since neither
/// the current index name nor the current column type identifies its origin.
#[derive(Default)]
pub(super) struct IndexOrigins(BTreeMap<String, TableOrigins>);

#[derive(Default)]
struct TableOrigins {
    marker: String,
    indexes: BTreeMap<String, Origin>,
}

struct Origin {
    marker: String,
    may_have_guard: bool,
}

impl IndexOrigins {
    pub fn resolve(
        &mut self,
        id: usize,
        schema: &Schema,
        steps: &mut [Step],
        inverse: &mut [Step],
    ) -> Result<()> {
        for step in steps {
            let table = &step.table;
            if let Target::Move(moved) = &step.target {
                if moved.rekey {
                    continue;
                }
                let mut previous = self.0.remove(&moved.from).ok_or(Error::Internal)?;
                for (new, old) in &moved.indexes {
                    if let Some(origin) = previous.indexes.remove(old) {
                        previous.indexes.insert(new.clone(), origin);
                    }
                }
                self.0.insert(table.clone(), previous);
                continue;
            }
            if matches!(step.target, Target::DropTable) {
                self.0.remove(table);
                continue;
            }
            let origins = self.0.entry(table.clone()).or_default();
            let indexes = &mut origins.indexes;
            match &mut step.target {
                Target::Table(_) => origins.marker.clone_from(&step.marker),
                Target::DropColumn(column) => {
                    if let Some(index) = &column.index {
                        indexes.remove(index);
                    }
                }
                Target::Index(name) | Target::ForeignIndex { index: name, .. } => {
                    // Includes CREATE INDEX and the atomic ALTER adding
                    // both the supporting index and its foreign key.
                    let may_have_guard = schema
                        .table(table)
                        .is_some_and(|t| t.columns.iter().any(|c| c.min.is_some_and(|n| n < 0)));
                    indexes.insert(
                        name.clone(),
                        Origin {
                            marker: step.marker.clone(),
                            may_have_guard,
                        },
                    );
                }
                Target::Foreign {
                    link,
                    index: Some(name),
                    ..
                } => {
                    // v3 stamps the column. A new implicit index has no
                    // comment. A retained explicit index is left alone.
                    if link.adding {
                        indexes.insert(
                            name.clone(),
                            Origin {
                                marker: String::new(),
                                may_have_guard: false,
                            },
                        );
                    } else {
                        indexes.remove(name);
                    }
                }
                Target::Transform {
                    renamed_indexes, ..
                } => {
                    for (from, to) in renamed_indexes {
                        // Only secondary indexes and FK backing indexes carry
                        // a CREATE marker. RENAME INDEX retains that marker.
                        if let Some(origin) = indexes.remove(from) {
                            indexes.insert(to.clone(), origin);
                        }
                    }
                }
                Target::Keys(alter) => {
                    for old in alter.old.iter_mut().filter(|k| !k.unique) {
                        let origin = indexes.remove(&old.name).ok_or(Error::Internal)?;
                        let Some(comment) = &mut old.comment else {
                            let renamed = alter
                                .new
                                .iter()
                                .find(|k| k.comment.is_none() && k.columns == old.columns)
                                .ok_or(Error::Internal)?;
                            indexes.insert(renamed.name.clone(), origin);
                            continue;
                        };
                        if *comment == origin.marker && !origin.may_have_guard {
                            continue;
                        }
                        // Require the same marker before DROP and after
                        // the inverse ADD. Never accept a catalog wildcard.
                        let undo = inverse
                            .iter_mut()
                            .find(|s| s.table == *table)
                            .ok_or(Error::Internal)?;
                        let Target::Keys(restore) = &mut undo.target else {
                            return Err(Error::Internal);
                        };
                        let added = restore
                            .new
                            .iter_mut()
                            .find(|k| k.name == old.name)
                            .ok_or(Error::Internal)?;
                        if origin.may_have_guard {
                            for slot in [&mut alter.guards, &mut restore.guards] {
                                slot.get_or_insert_with(|| {
                                    guards::Source::new(id, &origins.marker)
                                })
                                .track(&old.name, &origin.marker);
                            }
                        }
                        comment.clone_from(&origin.marker);
                        added.comment = Some(origin.marker);
                        undo.sql = restore.statement(table, None)?;
                    }
                    for new in alter.new.iter().filter(|k| !k.unique) {
                        if let Some(comment) = &new.comment {
                            indexes.insert(
                                new.name.clone(),
                                Origin {
                                    marker: comment.clone(),
                                    may_have_guard: false,
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

enum Clause {
    Fixed(String),
    AddIndex(usize),
}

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
    parts: Vec<Clause>,
    text: Vec<Text>,
    old_checks: Vec<String>,
    new_checks: Vec<String>,
    guards: Option<guards::Source>,
}

pub(super) fn compile_checks(
    table: &Table,
    add: &[CheckExpr],
    remove: &[CheckExpr],
) -> Result<Step> {
    let mut alter = Alter {
        auto_increment: table.column("id")?.kind == Kind::Key,
        ..Alter::default()
    };
    for rule in remove {
        let name = rule.name(table);
        alter
            .parts
            .push(Clause::Fixed(format!("DROP CHECK {}", ident(&name))));
        alter.old_checks.push(name);
    }
    for rule in add {
        alter.parts.push(Clause::Fixed(format!(
            "ADD {}",
            rule.declaration(table, crate::db::Dialect::MySql)
        )));
        alter.new_checks.push(rule.name(table));
    }
    Ok(Step {
        sql: alter.statement(&table.name, None)?,
        table: table.name.clone(),
        target: Target::Keys(Box::new(alter)),
        marker: String::new(),
    })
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

// MySQL uses the column name as the index name for an inline UNIQUE.
// Do not guess a suffix if an existing or generated name would collide.
pub(super) fn inline_name(before: &Table, after: &Table, column: &str) -> Result<String> {
    let same = |name: String| column.eq_ignore_ascii_case(&name);
    if column.eq_ignore_ascii_case("primary")
        || [before, after].iter().any(|t| {
            t.indexes.iter().any(|k| same(t.index_name(k)))
                || t.unique.iter().any(|k| same(t.key_name("uq", k)))
                || t.columns.iter().any(|c| same(constraint(&t.name, &c.name)))
        })
    {
        return Err(Error::Schema(format!(
            "ambiguous MySQL UNIQUE index name on {}.{column}",
            before.name
        )));
    }
    Ok(column.into())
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
            let name = match key.inline_column(before, after)? {
                Some(column) => inline_name(before, after, column)?,
                None => after.key_name(if key.unique { "uq" } else { "ix" }, &key.columns),
            };
            let quoted = ident(&name);
            if let Some(implicit) = supporting(schema, after, key)? {
                let (old, new) = if adding {
                    (implicit, name)
                } else {
                    (name, implicit)
                };
                alter.parts.push(Clause::Fixed(format!(
                    "RENAME INDEX {} TO {}",
                    ident(&old),
                    ident(&new)
                )));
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
            let clause = if !adding {
                Clause::Fixed(format!("DROP INDEX {quoted}"))
            } else if key.unique {
                Clause::Fixed(format!("ADD CONSTRAINT {quoted} UNIQUE ({columns})"))
            } else {
                Clause::AddIndex(alter.new.len())
            };
            alter.parts.push(clause);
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
    for c in after.columns.iter().filter(|c| c.kind == Kind::Text) {
        let indexed = |t: &Table| {
            t.unique
                .iter()
                .chain(&t.indexes)
                .any(|k| k.contains(&c.name))
        };
        let was = before.column(&c.name)?.unique || indexed(before);
        let now = c.unique || indexed(after);
        if was == now {
            continue;
        }
        let n = c.max_len.filter(|n| *n <= 768).ok_or_else(|| {
            Error::Schema(format!(
                "MySQL needs max_len <= 768 for a full index on {}.{}",
                after.name, c.name
            ))
        })?;
        let ty = |index| {
            if index {
                format!("varchar({n})")
            } else {
                "longtext".into()
            }
        };
        super::plan::metadata::preserve_marker(after, c)?;
        alter.text.push(Text {
            name: c.name.clone(),
            old: ty(was),
            new: ty(now),
            definition: column_definition(Dialect::MySql, after, c)?.0,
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
    fn capture(&self, table: &str, current: &Catalog) -> Result<Option<guards::Snapshot>> {
        self.guards
            .as_ref()
            .map(|guards| guards.capture(table, current))
            .transpose()
    }

    pub fn statement(&self, table: &str, current: Option<&Catalog>) -> Result<String> {
        let snapshot = match current {
            Some(catalog) => self.capture(table, catalog)?,
            None => None,
        };
        let mut clauses = Vec::with_capacity(self.parts.len() + self.text.len());
        for part in &self.parts {
            clauses.push(match part {
                Clause::Fixed(sql) => sql.clone(),
                Clause::AddIndex(position) => {
                    let index = &self.new[*position];
                    let name = ident(&index.name);
                    let columns = column_list(&index.columns);
                    let marker = index.marker(snapshot.as_ref()).ok_or(Error::Internal)?;
                    format!("ADD INDEX {name} ({columns}) COMMENT '{marker}'")
                }
            });
        }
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
        if let Some(snapshot) = snapshot
            && let Some(comment) = snapshot.replacement()
        {
            clauses.push(format!("COMMENT = '{comment}'"));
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
        let snapshot = self.capture(table, catalog)?;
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
            if f.kind == "table"
                && let Some(snapshot) = &snapshot
            {
                // Bind every guard byte on both sides of the ALTER. Use
                // the archived form even when the index still exists.
                let mut fact = f.clone();
                fact.stamp.clone_from(&snapshot.archived);
                untouched.push(std::borrow::Cow::Owned(fact));
                continue;
            }
            // catalog() has already verified the enforcement flag and the
            // entire predicate against the digest in the constraint name.
            if f.kind == "constraint"
                && (self.old_checks.contains(&f.name) || self.new_checks.contains(&f.name))
            {
                original &= self.old_checks.contains(&f.name);
                changed &= self.new_checks.contains(&f.name);
                count += 1;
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
            if !key.matches(f.kind, &meta, &f.stamp, snapshot.as_ref()) {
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
        original &= count == expected(&self.old) + self.old_checks.len();
        changed &= count == expected(&self.new) + self.new_checks.len();
        if original == changed || modified.len() != self.text.len() {
            return Err(Error::Schema(format!(
                "incomplete constraint or index change or schema drift on {table}"
            )));
        }
        supporting.sort();
        let bound = digest(&serde_json::to_vec(&(untouched, modified, supporting))?);
        Ok((bound, changed))
    }
}

impl Index {
    fn marker<'a>(&'a self, snapshot: Option<&'a guards::Snapshot>) -> Option<&'a str> {
        snapshot
            .and_then(|s| s.marker(&self.name))
            .or(self.comment.as_deref())
    }

    fn matches(
        &self,
        kind: &str,
        meta: &Value,
        stamp: &str,
        snapshot: Option<&guards::Snapshot>,
    ) -> bool {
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
                    && self.marker(snapshot).is_none_or(|s| s == stamp)
            }
            "constraint" => meta[0] == "UNIQUE" && meta[1] == "YES" && meta[2].is_null(),
            "member" => column(&meta[0], &meta[1]) && meta[2].is_null() && meta[3].is_null(),
            _ => false,
        }
    }
}

#[test]
fn adding_inline_uniqueness_requires_a_full_width_text_index() -> Result<()> {
    use crate::data::{Key, Migrations, Model};

    #[derive(Model)]
    #[model(name = "codes.Entry", table = "entry_code")]
    struct Entry {
        id: Key<Self>,
        code: String,
    }
    #[derive(Model)]
    #[model(name = "codes.Entry", table = "entry_code")]
    struct Distinct {
        id: Key<Self>,
        #[column(unique)]
        code: String,
    }
    let dir = tempfile::tempdir()?;
    let initial = Migrations::new(dir.path()).model::<Entry>();
    initial.make()?;
    super::Plan::compile(initial.ready()?, Dialect::MySql)?;
    let changed = Migrations::new(dir.path()).model::<Distinct>();
    changed.make()?;
    assert!(matches!(
        super::Plan::compile(changed.ready()?, Dialect::MySql),
        Err(Error::Schema(_))
    ));
    Ok(())
}
