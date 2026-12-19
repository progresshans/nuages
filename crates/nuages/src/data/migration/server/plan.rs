//! Compile a verified sequence of logical additions into one engine's DDL.
//! Foreign keys are installed after all referenced tables exist, including
//! cycles. Never translate arbitrary SQLite statements by substituting tokens.
use std::collections::BTreeSet;

use super::super::{
    HISTORY, History,
    schema::{Change, Column, Table, ident, module_object},
};
use super::digest;
use crate::{
    Error, Result,
    data::{Kind, OnDelete, Revision},
    db::{Dialect, module_ddl},
};

const INNODB: &str = " ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin";

pub(super) struct Plan {
    pub dialect: Dialect,
    pub batches: Vec<Batch>,
    pub tables: BTreeSet<String>,
}

pub(super) struct Batch {
    pub id: i64,
    pub checksum: String,
    pub ddl_checksum: String,
    pub steps: Vec<Step>,
}

pub(super) struct Step {
    pub sql: String,
    pub table: String,
    pub target: Target,
    #[cfg(feature = "mysql")]
    pub marker: String,
}

pub(super) enum Target {
    Table,
    Column(String),
    Index(String),
}

impl Plan {
    pub fn compile(history: History, dialect: Dialect) -> Result<Self> {
        let mut tables = BTreeSet::from([HISTORY.to_owned()]);
        let mut batches = Vec::new();
        for (entry, checksum) in history.entries {
            let schema = &entry.after;
            let mut steps = Vec::new();
            let mut foreign_keys = Vec::new();
            for op in &entry.operations {
                match op {
                    Change::AddModule { name } => {
                        let module = module_ddl(dialect, name, &schema.modules[name])?;
                        if module.is_empty() {
                            return Err(Error::Schema(format!("no DDL for module {name}")));
                        }
                        for sql in module {
                            let sql = sql.trim().trim_end_matches(';').trim();
                            let (object, table) = module_object(sql)?;
                            if table {
                                steps.push(Step::new(dialect, object, Target::Table, sql, ""));
                            } else {
                                let owner = sql
                                    .split_once(" ON ")
                                    .and_then(|(_, s)| s.split([' ', '(']).next())
                                    .ok_or_else(|| {
                                        Error::Schema(format!("missing owner of index {object}"))
                                    })?;
                                steps.push(Step::new(
                                    dialect,
                                    owner.trim_matches('"'),
                                    Target::Index(object.into()),
                                    sql,
                                    "",
                                ));
                            }
                        }
                    }
                    Change::CreateTable { model } => {
                        let t = &schema.models[model];
                        let mut fields = Vec::new();
                        let mut checks = Vec::new();
                        for c in &t.columns {
                            let (definition, check) = definition(dialect, t, c)?;
                            fields.push(definition);
                            checks.extend(check);
                            if c.kind == Kind::Ref {
                                foreign_keys.push(foreign(dialect, t, c)?);
                            }
                        }
                        fields.extend(checks);
                        let engine = if dialect == Dialect::MySql {
                            INNODB
                        } else {
                            ""
                        };
                        let sql = format!(
                            "CREATE TABLE {} ({}){engine}",
                            ident(&t.name),
                            fields.join(", ")
                        );
                        steps.push(Step::new(dialect, &t.name, Target::Table, &sql, ""));
                    }
                    Change::AddColumn { model, column } => {
                        let t = &schema.models[model];
                        let c = t.column(column)?;
                        let (definition, check) = definition(dialect, t, c)?;
                        let head =
                            format!("ALTER TABLE {} ADD COLUMN {definition}", ident(&t.name));
                        let tail = check
                            .map(|check| format!(", ADD {check}"))
                            .unwrap_or_default();
                        steps.push(Step::new(
                            dialect,
                            &t.name,
                            Target::Column(column.clone()),
                            &head,
                            &tail,
                        ));
                        if c.kind == Kind::Ref {
                            foreign_keys.push(foreign(dialect, t, c)?);
                        }
                    }
                }
            }
            steps.extend(foreign_keys);
            for step in &steps {
                validate_name(&step.table, dialect)?;
                match &step.target {
                    Target::Table if !tables.insert(step.table.clone()) => {
                        return Err(Error::Schema(format!("duplicate table {}", step.table)));
                    }
                    Target::Index(name) | Target::Column(name) => {
                        validate_name(name, dialect)?;
                        if !tables.contains(&step.table) {
                            return Err(Error::Schema(format!(
                                "missing target table {}",
                                step.table
                            )));
                        }
                    }
                    _ => {}
                }
            }
            let sql = steps.iter().map(|s| s.sql.as_str()).collect::<Vec<_>>();
            let ddl_checksum = digest(&serde_json::to_vec(&sql)?);
            batches.push(Batch {
                id: entry.id as i64,
                checksum,
                ddl_checksum,
                steps,
            });
        }
        Ok(Self {
            dialect,
            batches,
            tables,
        })
    }
}

impl Step {
    fn new(dialect: Dialect, table: &str, target: Target, head: &str, tail: &str) -> Self {
        // MySQL atomically installs this marker with its DDL. It allows a
        // restart to tell a completed operation from a same-name collision.
        let marker = if dialect == Dialect::MySql {
            format!("nuages:{}", digest(format!("{head}{tail}").as_bytes()))
        } else {
            String::new()
        };
        let comment = if marker.is_empty() {
            String::new()
        } else {
            format!(" COMMENT '{marker}'")
        };
        Self {
            table: table.into(),
            target,
            sql: format!("{head}{comment}{tail}"),
            #[cfg(feature = "mysql")]
            marker,
        }
    }
}

fn validate_name(name: &str, dialect: Dialect) -> Result<()> {
    let max = if dialect == Dialect::Postgres { 63 } else { 64 };
    if name.is_empty()
        || name.len() > max
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::Schema(format!(
            "invalid identifier for {dialect:?}: {name} (at most {max} ASCII bytes)"
        )));
    }
    Ok(())
}

pub(super) fn constraint(table: &str, column: &str) -> String {
    let hash = digest(format!("{table}.{column}").as_bytes());
    format!("nuages_{}", &hash[..32])
}

fn definition(dialect: Dialect, t: &Table, c: &Column) -> Result<(String, Option<String>)> {
    validate_name(&c.name, dialect)?;
    let name = ident(&c.name);
    let mysql = dialect == Dialect::MySql;
    let mut checks = Vec::new();
    let ty = match c.kind {
        // MySQL forbids CHECK on AUTO_INCREMENT. The ORM never binds an
        // explicit key and rejects nonpositive values when decoding rows.
        Kind::Key if mysql => "BIGINT AUTO_INCREMENT PRIMARY KEY".into(),
        Kind::Key => {
            checks.push(format!("{name} > 0"));
            "BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY".into()
        }
        Kind::Revision => {
            checks.push(format!("{name} BETWEEN 1 AND {}", Revision::MAX));
            "BIGINT DEFAULT 1".into()
        }
        Kind::Bool => {
            checks.push(format!("{name} IN (0, 1)"));
            "BIGINT".into()
        }
        Kind::Ref => "BIGINT".into(),
        Kind::Text => {
            if let Some(n) = c.max_len {
                checks.push(format!("CHAR_LENGTH({name}) <= {n}"));
            }
            if mysql {
                checks.push(format!("INSTR({name}, X'00') = 0"));
                if c.unique {
                    // The full utf8mb4 key must fit InnoDB's 3072-byte index.
                    // A prefix index would change the meaning of equality.
                    let n = c.max_len.filter(|n| *n <= 768).ok_or_else(|| {
                        Error::Schema(format!(
                            "MySQL needs max_len <= 768 for a full unique utf8mb4 index on {}.{}",
                            t.name, c.name
                        ))
                    })?;
                    format!("VARCHAR({n}) COLLATE utf8mb4_0900_bin")
                } else {
                    "LONGTEXT COLLATE utf8mb4_0900_bin".into()
                }
            } else {
                "TEXT COLLATE \"C\"".into()
            }
        }
    };
    let mut definition = format!("{name} {ty}");
    if !c.nullable && c.kind != Kind::Key {
        definition.push_str(" NOT NULL");
    }
    if let Some(value) = c.default {
        definition.push_str(if value { " DEFAULT 1" } else { " DEFAULT 0" });
    }
    if c.unique && !matches!(c.kind, Kind::Key | Kind::Ref) {
        definition.push_str(" UNIQUE");
    }
    let check = (!checks.is_empty()).then(|| {
        format!(
            "CONSTRAINT {} CHECK ({})",
            ident(&constraint(&t.name, &c.name)),
            checks.join(" AND ")
        )
    });
    Ok((definition, check))
}

fn foreign(dialect: Dialect, t: &Table, c: &Column) -> Result<Step> {
    let target = c
        .target
        .as_deref()
        .ok_or_else(|| Error::Schema(format!("missing target of {}.{}", t.name, c.name)))?;
    validate_name(target, dialect)?;
    let delete = match c.on_delete {
        Some(OnDelete::Restrict) => "RESTRICT",
        Some(OnDelete::Cascade) => "CASCADE",
        Some(OnDelete::SetNull) if c.nullable => "SET NULL",
        _ => {
            return Err(Error::Schema(format!(
                "invalid on_delete for {}.{}",
                t.name, c.name
            )));
        }
    };
    let key = constraint(&t.name, &c.name);
    let name = ident(&key);
    let field = ident(&c.name);
    let table = ident(&t.name);
    let fk = format!(
        "ADD CONSTRAINT {name} FOREIGN KEY ({field}) REFERENCES {} (id) ON DELETE {delete}",
        ident(target)
    );
    let (head, tail) = if dialect == Dialect::MySql {
        let unique = if c.unique { "UNIQUE " } else { "" };
        (
            format!("ALTER TABLE {table} ADD {unique}INDEX {name} ({field})"),
            format!(", {fk}"),
        )
    } else {
        let unique = if c.unique {
            format!(", ADD UNIQUE ({field})")
        } else {
            String::new()
        };
        (format!("ALTER TABLE {table} {fk}{unique}"), String::new())
    };
    Ok(Step::new(
        dialect,
        &t.name,
        Target::Index(key),
        &head,
        &tail,
    ))
}
