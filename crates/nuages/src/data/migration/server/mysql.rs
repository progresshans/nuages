//! InnoDB DDL implicitly commits. The durable journal describes the last
//! verified prefix. A session lock spans commits. Additions carry operation
//! markers, while index edits also verify the unchanged catalog in key_journal.
mod account;
mod baseline;
mod created;
mod foreign;
pub(super) mod identity;
pub(super) mod key_journal;
mod model_checks;
mod removal;
mod rename;

pub(super) use created::Created;

use super::super::{
    schema::{Column, ident},
    upgrade::Edit,
};
use crate::data::Kind;
use sqlx::{AssertSqlSafe, Connection, MySqlConnection};
use std::{borrow::Cow, collections::BTreeMap};

use super::{
    Catalog, Dialect, Error, Fact, HISTORY, Migrations, Plan, READ_HISTORY, Result, State, Step,
    Target, ddl_error, mismatch, plan::constraint,
};

// Omit AUTO_INCREMENT position, row counts and index statistics. These change
// during normal writes. Include effects that change constraints or comparison.
const METADATA:&[(&str,&str)]=&[
    ("table","SELECT TABLE_NAME,TABLE_NAME,TABLE_COMMENT,
        CAST(JSON_ARRAY(TABLE_TYPE,ENGINE,TABLE_COLLATION,ROW_FORMAT,CREATE_OPTIONS) AS CHAR)
        FROM information_schema.tables WHERE TABLE_SCHEMA=DATABASE()"),
    ("column","SELECT TABLE_NAME,COLUMN_NAME,COLUMN_COMMENT,
        CAST(JSON_ARRAY(COLUMN_TYPE,IS_NULLABLE,ORDINAL_POSITION,COLUMN_DEFAULT,COLLATION_NAME,
                        EXTRA,GENERATION_EXPRESSION) AS CHAR)
        FROM information_schema.columns WHERE TABLE_SCHEMA=DATABASE()"),
    ("index","SELECT TABLE_NAME,INDEX_NAME,INDEX_COMMENT,
        CAST(JSON_ARRAY(NON_UNIQUE,SEQ_IN_INDEX,COLUMN_NAME,COLLATION,SUB_PART,INDEX_TYPE,
                        IS_VISIBLE,EXPRESSION) AS CHAR)
        FROM information_schema.statistics WHERE TABLE_SCHEMA=DATABASE()"),
    ("constraint","SELECT t.TABLE_NAME,t.CONSTRAINT_NAME,'',
        CAST(JSON_ARRAY(t.CONSTRAINT_TYPE,t.ENFORCED,c.CHECK_CLAUSE) AS CHAR)
        FROM information_schema.table_constraints t
        LEFT JOIN information_schema.check_constraints c
        ON t.CONSTRAINT_TYPE='CHECK' AND t.CONSTRAINT_SCHEMA=c.CONSTRAINT_SCHEMA
            AND t.CONSTRAINT_NAME=c.CONSTRAINT_NAME
        WHERE t.TABLE_SCHEMA=DATABASE()"),
    ("member","SELECT TABLE_NAME,CONSTRAINT_NAME,'',
        CAST(JSON_ARRAY(ORDINAL_POSITION,COLUMN_NAME,REFERENCED_TABLE_NAME,REFERENCED_COLUMN_NAME,
                        IF(REFERENCED_TABLE_SCHEMA=DATABASE(),1,0)) AS CHAR)
        FROM information_schema.key_column_usage WHERE TABLE_SCHEMA=DATABASE()"),
    ("foreign","SELECT TABLE_NAME,CONSTRAINT_NAME,'',
        CAST(JSON_ARRAY(UPDATE_RULE,DELETE_RULE,REFERENCED_TABLE_NAME,UNIQUE_CONSTRAINT_NAME) AS CHAR)
        FROM information_schema.referential_constraints WHERE CONSTRAINT_SCHEMA=DATABASE()"),
    ("trigger","SELECT EVENT_OBJECT_TABLE,TRIGGER_NAME,'',ACTION_STATEMENT
        FROM information_schema.triggers WHERE TRIGGER_SCHEMA=DATABASE()"),
];

pub(super) async fn catalog(conn: &mut MySqlConnection, plan: &Plan) -> Result<Catalog> {
    let mut catalog = Catalog::default();
    for &(kind, query) in METADATA {
        let rows: Vec<(String, String, String, String)> =
            sqlx::query_as(query).fetch_all(&mut *conn).await?;
        for (table, name, stamp, detail) in rows {
            if !plan.tables.contains(&table) {
                continue;
            }
            if kind == "trigger" {
                return Err(Error::Schema(format!("unexpected trigger on {table}")));
            }
            if kind == "table" {
                let fields: serde_json::Value = serde_json::from_str(&detail)?;
                if fields[0] != "BASE TABLE"
                    || fields[1] != "InnoDB"
                    || fields[2] != "utf8mb4_0900_bin"
                {
                    return Err(Error::Schema(format!(
                        "expected InnoDB with utf8mb4_0900_bin at {table}"
                    )));
                }
                if table == HISTORY && stamp != "nuages:history:1" {
                    return Err(mismatch(0, "unexpected history table"));
                }
            }
            let detail = if kind == "constraint" && name.starts_with("nuages_ck_") {
                // Between RENAME TABLE and the following ALTER, the CHECK
                // still carries its previous table-derived identifier.
                let owner = plan
                    .batches
                    .iter()
                    .flat_map(|b| &b.steps)
                    .find_map(|step| {
                        if let Target::Move(moved) = &step.target
                            && step.table == table
                            && moved.checks.values().any(|old| old == &name)
                        {
                            Some(&moved.from)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(&table);
                model_checks::canonical(owner, &name, &detail)?
            } else {
                detail
            };
            catalog.0.insert(Fact {
                table,
                kind,
                name,
                stamp,
                detail,
            });
        }
    }
    Ok(catalog)
}

impl Step {
    pub(super) fn object_checkpoint(&self) -> bool {
        matches!(
            self.target,
            Target::Move(_) | Target::DropTable | Target::DropColumn(_)
        )
    }

    // A prior snapshot must match exactly once we remove the *one* declared
    // operation. Never skip DDL just because an object with its name exists.
    pub(super) fn completed(
        &self,
        catalog: &Catalog,
        before: &str,
        created: &Created,
    ) -> Result<bool> {
        if !created.matches(self, catalog) {
            return Ok(false);
        }
        if let Target::Table(checks) = &self.target {
            let mut seen = 0;
            for fact in catalog.0.iter().filter(|f| {
                f.table == self.table && f.kind == "constraint" && f.name.starts_with("nuages_ck_")
            }) {
                if !checks.contains(&fact.name) {
                    return Ok(false);
                }
                seen += 1;
            }
            if seen != checks.len() {
                return Ok(false);
            }
        }
        let mut stamp = None;
        let mut previous = Vec::new();
        let extra = if let Target::Column(name) = &self.target {
            Some(constraint(&self.table, name))
        } else {
            None
        };
        for fact in &catalog.0 {
            if fact.table != self.table {
                previous.push(fact);
                continue;
            }
            let (primary, effect) = match &self.target {
                Target::Keys(_)
                | Target::Move(_)
                | Target::RenameObject
                | Target::DropColumn(_)
                | Target::DropTable => {
                    return Err(Error::Internal);
                }
                Target::Account(op) => {
                    let next = self.saved_counter(catalog)?;
                    let expected = account::marker(self, catalog, before, next, true)?;
                    return Ok(catalog.0.iter().any(|fact| {
                        fact.table == self.table
                            && fact.kind == "column"
                            && fact.name == op.column
                            && fact.stamp == expected
                    }));
                }
                Target::Foreign { link, .. } => {
                    let next = self.saved_counter(catalog)?;
                    let expected = foreign::marker(self, catalog, before, next, true)?;
                    return Ok(catalog.0.iter().any(|f| {
                        f.table == self.table
                            && f.kind == "column"
                            && f.name == link.column
                            && f.stamp == expected
                    }));
                }
                Target::Transform {
                    edit,
                    column,
                    renamed_indexes,
                    ..
                } => {
                    if !renamed_indexes.is_empty() {
                        let next = self.saved_counter(catalog)?;
                        let expected = rename::marker(self, catalog, before, next, true)?;
                        return Ok(catalog.0.iter().any(|f| {
                            f.table == self.table
                                && f.kind == "column"
                                && f.name == column.name
                                && f.stamp == expected
                        }));
                    }
                    return self.transformed(catalog, before, edit, column);
                }
                Target::Table(_) => (fact.kind == "table", true),
                Target::Column(name) => (
                    fact.kind == "column" && fact.name == *name,
                    // A prior FK rename can leave its original symbol here.
                    // ADD COLUMN only owns the new CHECK, never that FK.
                    fact.kind == "constraint"
                        && extra.as_ref() == Some(&fact.name)
                        && serde_json::from_str::<serde_json::Value>(&fact.detail)?[0] == "CHECK",
                ),
                Target::Index(name) => (
                    fact.kind == "index" && fact.name == *name,
                    matches!(fact.kind, "constraint" | "member" | "foreign") && fact.name == *name,
                ),
                Target::ForeignIndex { index, symbol } => {
                    // A one-to-one index can also add a UNIQUE. Only its
                    // UNIQUE facts follow the index name. Preserve the old
                    // FK with that same name in the journal fingerprint.
                    let unique = fact.name == *index
                        && match fact.kind {
                            "constraint" => {
                                serde_json::from_str::<serde_json::Value>(&fact.detail)?[0]
                                    == "UNIQUE"
                            }
                            "member" => serde_json::from_str::<serde_json::Value>(&fact.detail)?[2]
                                .is_null(),
                            _ => false,
                        };
                    let foreign = fact.name == *symbol
                        && matches!(fact.kind, "constraint" | "member" | "foreign");
                    (
                        fact.kind == "index" && fact.name == *index,
                        unique || foreign,
                    )
                }
            };
            if primary {
                if stamp.is_some_and(|s| s != fact.stamp.as_str()) {
                    return Ok(false);
                }
                stamp = Some(fact.stamp.as_str());
            } else if !effect {
                previous.push(fact);
            }
        }
        match stamp {
            Some(s) if s == self.marker => {
                Ok(super::digest(&serde_json::to_vec(&previous)?) == before)
            }
            Some(s)
                if matches!(
                    self.target,
                    Target::Column(_) | Target::Index(_) | Target::ForeignIndex { .. }
                ) =>
            {
                Ok(s == self.addition_marker(previous.into_iter(), before, true)?)
            }
            _ => Ok(false),
        }
    }
}

// MySQL can print the very same CHECK first as ">= -(3)" and after
// another ALTER as ">= -3". Only recognize the generated name and exact
// expression. Never rewrite a file checksum or the generated DDL plan.
pub(super) fn stable_minimum(fact: &Fact) -> Option<Fact> {
    minimum_spelling(fact, false)
}

fn minimum_spelling(fact: &Fact, initial: bool) -> Option<Fact> {
    if fact.kind != "constraint" || !fact.detail.contains(" >= -") {
        return None;
    }
    let meta: serde_json::Value = serde_json::from_str(&fact.detail).ok()?;
    let [kind, enforced, clause] = meta.as_array()?.as_slice() else {
        return None;
    };
    if kind != "CHECK" || enforced != "YES" {
        return None;
    }
    let expr = clause.as_str()?;
    let (column, literal) = expr.strip_prefix("(`")?.split_once("` >= -")?;
    let magnitude = if initial {
        literal.strip_suffix(')')?
    } else {
        literal.strip_prefix('(')?.strip_suffix("))")?
    };
    let min: i64 = format!("-{magnitude}").parse().ok()?;
    if column.is_empty()
        || min >= 0
        || magnitude != min.unsigned_abs().to_string()
        || constraint(&fact.table, column) != fact.name
        || !column
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let mut stable = fact.clone();
    let spelling = if initial {
        format!("(`{column}` >= -({magnitude}))")
    } else {
        format!("(`{column}` >= {min})")
    };
    stable.detail = fact.detail.replacen(expr, &spelling, 1);
    Some(stable)
}

#[cfg(test)]
#[test]
fn reprinted_minimum_keeps_the_guard_but_changed_checks_do_not() -> Result<()> {
    let fact = |expr: &str| Fact {
        table: "stock".into(),
        name: constraint("stock", "units"),
        kind: "constraint",
        stamp: String::new(),
        detail: serde_json::json!(["CHECK", "YES", expr]).to_string(),
    };
    let step = Step {
        table: "stock".into(),
        target: Target::Column("note".into()),
        sql: String::new(),
        marker: "nuages:test".into(),
    };
    let initial = Catalog([fact("(`units` >= -(3))")].into());
    let before = initial.hash()?;
    let column = Fact {
        table: "stock".into(),
        name: "note".into(),
        kind: "column",
        stamp: step.addition_marker(initial.0.iter(), &before, false)?,
        detail: String::new(),
    };
    let completed = |expr: &str| {
        step.completed(
            &Catalog([column.clone(), fact(expr)].into()),
            &before,
            &Created::default(),
        )
    };
    assert!(completed("(`units` >= -3)")?);
    assert!(completed("(`units` >= -(3))")?);
    assert!(!completed("(`units` >= -4)")?);
    assert!(!completed("(`other` >= -(3))")?);
    assert!(!completed("(`units` >= -(3)) or 1")?);
    let original = minimum_spelling(&fact("(`units` >= -3)"), true).unwrap();
    assert_eq!(original.detail, fact("(`units` >= -(3))").detail);
    for other in [
        "(`other` >= -3)",
        "(`units` >= -03)",
        "(`units` >= -0)",
        "(`units` > -3)",
        "(`units` >= -3) or 1",
    ] {
        assert!(minimum_spelling(&fact(other), true).is_none());
    }
    assert_eq!(before, initial.hash()?);
    Ok(())
}

#[test]
fn legacy_counter_proof_and_uuid_proof_cannot_be_interchanged() -> Result<()> {
    let step = |primary| Step {
        table: "line".into(),
        sql: String::new(),
        marker: "nuages:rename".into(),
        target: Target::Transform {
            primary,
            renamed_indexes: vec![],
            edit: Edit::Rename {
                from: "old_units".into(),
                to: "units".into(),
            },
            column: Column {
                name: "units".into(),
                kind: Kind::Integer,
                native: false,
                nullable: false,
                unique: false,
                default: None,
                literal_default: None,
                generated: None,
                max_len: None,
                db_comment: None,
                db_tablespace: None,
                min: None,
                target: None,
                on_delete: None,
            },
        },
    };
    let installed = |stamp: String| {
        Catalog(
            [Fact {
                table: "line".into(),
                kind: "column",
                name: "units".into(),
                stamp,
                detail: serde_json::json!(["bigint", "NO", 2, null, null, "", ""]).to_string(),
            }]
            .into(),
        )
    };
    let before = "previous";
    // Earlier versions serialized an i64 directly into this proof and
    // stored its exact decimal value in the column's comment.
    let guard = super::digest(&serde_json::to_vec(&(before, Vec::<Fact>::new(), 42_i64))?);
    let old = installed(format!("nuages:rename:{guard}:42"));
    let integer = step(Kind::Key);
    let uuid = step(Kind::UuidKey);
    assert!(integer.completed(&old, before, &Created::default())?);
    assert!(!uuid.completed(&old, before, &Created::default())?);
    let Target::Transform { edit, .. } = &uuid.target else {
        return Err(Error::Internal);
    };
    let current =
        installed(uuid.transform_marker(&Catalog::default(), before, edit, None, false)?);
    assert!(uuid.completed(&current, before, &Created::default())?);
    assert!(!matches!(
        integer.completed(&current, before, &Created::default()),
        Ok(true)
    ));
    Ok(())
}

impl Step {
    fn retained<'a>(&self, fact: &'a Fact) -> Cow<'a, Fact> {
        if fact.table == self.table
            && let Some(stable) = stable_minimum(fact)
        {
            return Cow::Owned(stable);
        }
        Cow::Borrowed(fact)
    }

    // Added columns/indexes normally prove ownership by removing their
    // effects and comparing the remainder directly with the prior digest.
    // If MySQL may reprint a negative literal, stamp that remainder as well.
    fn addition_marker<'a>(
        &self,
        facts: impl Iterator<Item = &'a Fact>,
        before: &str,
        verifying: bool,
    ) -> Result<String> {
        let retained: Vec<_> = facts.map(|f| self.retained(f)).collect();
        if !verifying && !retained.iter().any(|f| matches!(f, Cow::Owned(_))) {
            return Ok(self.marker.clone());
        }
        let guard = super::digest(&serde_json::to_vec(&(before, retained))?);
        Ok(format!("{}:{guard}", self.marker))
    }
}

fn needs_column_check(column: &Column) -> bool {
    match column.kind {
        Kind::Decimal { .. } | Kind::WideDecimal { .. } if column.native => false,
        Kind::Ref | Kind::UuidRef | Kind::Binary | Kind::Float | Kind::Document => false,
        Kind::Integer => column.min.is_some(),
        _ => true,
    }
}

fn check_matches(column: &Column, expr: &str) -> bool {
    // information_schema exposes MySQL's canonical expression, with
    // identifiers quoted and INSTR(column, X'00') rewritten as LOCATE.
    // Names alone cannot certify a change after an implicit commit.
    let col = format!("`{}`", column.name);
    match column.kind {
        Kind::Date | Kind::UtcDateTime if column.native => expr == format!("(year({col}) >= 1000)"),
        Kind::LocalTime if column.native => {
            expr == format!("(cast({col} as decimal(13,6)) between 0 and 235959.999999)")
        }
        Kind::Bool => expr == format!("({col} in (0,1))"),
        Kind::Integer => column.min.is_some_and(|n| {
            expr == format!("({col} >= {n})")
                || (n < 0 && expr == format!("({col} >= -({}))", n.unsigned_abs()))
        }),
        Kind::WideDecimal { precision, .. } if !column.native => {
            // MySQL 8.4 returns 0x5C27 around both literals in
            // CHECK_CLAUSE. Match the complete expected clause in either
            // catalog spelling. Never unescape database input or drop a
            // comparison, and keep the original DDL fingerprint unchanged.
            let expected = super::plan::mysql_wide_check(&col, precision);
            expr == expected || expr == expected.replace('\'', "\\'")
        }
        Kind::Date | Kind::LocalTime | Kind::UtcDateTime | Kind::Decimal { .. } => {
            // MySQL 8.4's CHECK_CLAUSE for the exact expressions emitted
            // by plan::column_definition, including the DECIMAL cast.
            column.kind.encoded_range().is_ok_and(|(min, max)| {
                if min < 0 {
                    expr == format!(
                        "((({col} + cast({} as decimal(20,0))) >= 0) and ({col} <= {max}))",
                        min.unsigned_abs()
                    )
                } else {
                    expr == format!("({col} between {min} and {max})")
                }
            })
        }
        Kind::Text => {
            let nul = format!("(locate(0x00,{col}) = 0)");
            match column.max_len {
                Some(n) => expr == format!("((char_length({col}) <= {n}) and {nul})"),
                None => expr == nul,
            }
        }
        _ => false,
    }
}

#[test]
fn wide_decimal_recovery_recognizes_the_catalog_not_a_weakened_expression() -> Result<()> {
    use crate::data::{Key, Model};
    #[derive(Model)]
    #[model(name = "test.Quote", table = "catalog_quote")]
    struct Quote {
        id: Key<Self>,
        amount: crate::WideDecimal<38, 10>,
    }
    let root = tempfile::tempdir()?;
    let schema = Migrations::new(root.path()).model::<Quote>().schema()?;
    let field = schema.models[Quote::NAME].column("amount")?;
    // Observed on 8.4.13, after ALTER TABLE ... CHANGE COLUMN.
    let observed = r"(regexp_like(`amount`,_utf8mb4\'^[01][0-9]{38}$\') and (`amount` > _utf8mb4\'000000000000000000000000000000000000000\'))";
    assert!(check_matches(field, observed));
    assert!(check_matches(field, &observed.replace("\\'", "'")));
    for invalid in [
        observed.replace("[01]", "[012]"),
        observed.replace("{38}", "{37}"),
        observed.replace("`amount`", "`previous`"),
        observed.replacen("\\'", "'", 1),
        observed.replace(" > ", " >= "),
        observed.replace(" and ", " or "),
    ] {
        assert!(!check_matches(field, &invalid));
    }
    let mut native = field.clone();
    native.native = true;
    assert!(needs_column_check(field));
    assert!(!needs_column_check(&native));
    assert!(!check_matches(&native, observed));
    Ok(())
}

// Replacing an existing column changes both its definition and CHECK.
// Bind the DDL marker to the full pre-operation digest and to the unchanged
// part of the catalog. That proof survives an implicit commit and reconnect.
impl Step {
    fn transform_marker(
        &self,
        catalog: &Catalog,
        before: &str,
        edit: &Edit,
        next: Option<i64>,
        exact: bool,
    ) -> Result<String> {
        let destination = edit.destination();
        let source = match edit {
            Edit::Rename { from, .. } => from.as_str(),
            _ => destination,
        };
        let old_check = constraint(&self.table, source);
        let new_check = constraint(&self.table, destination);
        let retained: Vec<_> = catalog
            .0
            .iter()
            .filter(|f| {
                f.table != self.table
                    || !match f.kind {
                        "column" => f.name == source || f.name == destination,
                        "constraint" => f.name == old_check || f.name == new_check,
                        _ => false,
                    }
            })
            .map(|f| {
                if exact {
                    Cow::Borrowed(f)
                } else {
                    self.retained(f)
                }
            })
            .collect();
        let proof = if matches!(
            edit,
            Edit::Nullability { .. }
                | Edit::FromUnits { .. }
                | Edit::ToUnits { .. }
                | Edit::Narrow { .. }
                | Edit::Precision { .. }
        ) {
            // The column must retain its storage type, ordinal, collation and default.
            let column = catalog
                .0
                .iter()
                .find(|f| f.table == self.table && f.kind == "column" && f.name == destination)
                .ok_or(Error::Storage)?;
            if matches!(edit, Edit::Nullability { .. }) {
                // Ignore only IS_NULLABLE, the attribute changed in this edit.
                let mut metadata: serde_json::Value = serde_json::from_str(&column.detail)?;
                let fields = metadata
                    .as_array_mut()
                    .filter(|f| f.len() == 7)
                    .ok_or(Error::Storage)?;
                fields.remove(1);
                serde_json::to_vec(&(before, retained, next, metadata))?
            } else {
                serde_json::to_vec(&(before, retained, next, &column.detail))?
            }
        } else {
            serde_json::to_vec(&(before, retained, next))?
        };
        let guard = super::digest(&proof);
        Ok(self.guard_marker(&guard, next))
    }

    // serde serializes Some(n) as n. Both the guard hash and the marker
    // spelling remain identical for in-flight integer-key migrations.
    fn guard_marker(&self, guard: &str, next: Option<i64>) -> String {
        match next {
            Some(n) => format!("{}:{guard}:{n}", self.marker),
            None => format!("{}:{guard}:uuid", self.marker),
        }
    }

    fn saved_counter(&self, catalog: &Catalog) -> Result<Option<i64>> {
        if self.edited_key_kind() == Some(Kind::UuidKey) {
            // The exact :uuid marker is checked by the same catalog proof.
            return Ok(None);
        }
        let destination = match &self.target {
            Target::Transform { edit, .. } => edit.destination(),
            Target::Foreign { link, .. } => link.column.as_str(),
            Target::Account(op) => op.column.as_str(),
            _ => return Err(Error::Internal),
        };
        let next = catalog
            .0
            .iter()
            .find(|f| f.table == self.table && f.kind == "column" && f.name == destination)
            .and_then(|c| c.stamp.rsplit_once(':'))
            .and_then(|(_, n)| n.parse::<i64>().ok())
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                Error::Schema(format!(
                    "missing saved key sequence on {}.{destination}",
                    self.table
                ))
            })?;
        Ok(Some(next))
    }

    fn transformed(
        &self,
        catalog: &Catalog,
        before: &str,
        edit: &Edit,
        expected: &Column,
    ) -> Result<bool> {
        let next = self.saved_counter(catalog)?;
        let marker = self.transform_marker(catalog, before, edit, next, false)?;
        let name = edit.destination();
        let check = constraint(&self.table, name);
        let mut column_found = false;
        let mut constraint_found = false;
        let needs_check = needs_column_check(expected);
        for f in catalog.0.iter().filter(|f| f.table == self.table) {
            if let Edit::Rename { from, .. } = edit
                && ((f.kind == "column" && f.name == *from)
                    || (f.kind == "constraint" && f.name == constraint(&self.table, from)))
            {
                return Ok(false);
            }
            if f.kind == "column" && f.name == name {
                let meta: serde_json::Value = serde_json::from_str(&f.detail)?;
                let storage = match expected.kind {
                    Kind::Bool if expected.native => meta[0] == "tinyint(1)" && meta[4].is_null(),
                    Kind::Date if expected.native => meta[0] == "date" && meta[4].is_null(),
                    Kind::LocalTime if expected.native => meta[0] == "time(6)" && meta[4].is_null(),
                    Kind::UtcDateTime if expected.native => {
                        meta[0] == "datetime(6)" && meta[4].is_null()
                    }
                    Kind::Decimal { precision, scale } | Kind::WideDecimal { precision, scale }
                        if expected.native =>
                    {
                        meta[0] == format!("decimal({precision},{scale})") && meta[4].is_null()
                    }
                    Kind::WideDecimal { precision, .. } => {
                        meta[0] == format!("varchar({})", precision + 1)
                            && meta[4] == "utf8mb4_0900_bin"
                    }
                    Kind::Binary => meta[0] == "longblob" && meta[4].is_null(),
                    Kind::Float => meta[0] == "double" && meta[4].is_null(),
                    Kind::Document if expected.native => meta[0] == "json" && meta[4].is_null(),
                    Kind::Text | Kind::Document => {
                        meta[0] == "longtext" && meta[4] == "utf8mb4_0900_bin"
                    }
                    Kind::Integer
                    | Kind::Bool
                    | Kind::Date
                    | Kind::LocalTime
                    | Kind::UtcDateTime
                    | Kind::Decimal { .. } => meta[0] == "bigint" && meta[4].is_null(),
                    _ => false,
                };
                let default = expected.mysql_default_matches(&meta);
                // Accept guards emitted by an earlier release using the exact
                // pre-ALTER spelling on both sides of the comparison.
                column_found = (f.stamp == marker
                    || f.stamp == self.transform_marker(catalog, before, edit, next, true)?)
                    && storage
                    && default
                    && meta[1] == if expected.nullable { "YES" } else { "NO" };
            }
            if f.kind == "constraint" && f.name == check {
                let meta: serde_json::Value = serde_json::from_str(&f.detail)?;
                if meta[0] != "CHECK"
                    || meta[1] != "YES"
                    || !meta[2].as_str().is_some_and(|s| check_matches(expected, s))
                {
                    return Ok(false);
                }
                constraint_found = true;
            }
        }
        Ok(column_found && constraint_found == needs_check)
    }
}

async fn next_key(conn: &mut MySqlConnection, table: &str) -> Result<i64> {
    sqlx::query("SET SESSION information_schema_stats_expiry=0")
        .execute(&mut *conn)
        .await?;
    let counter = || {
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT CAST(AUTO_INCREMENT AS SIGNED) FROM information_schema.tables
         WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME=?",
        )
        .bind(table)
    };
    let mut next = counter().fetch_one(&mut *conn).await?;
    if next.is_none() {
        // InnoDB can expose NULL for a newly created table until it is
        // opened. A bounded read initializes metadata without allocating an
        // ID. Never substitute MAX(id) + 1 or guess from the empty row set.
        sqlx::query(AssertSqlSafe(format!(
            "SELECT id FROM {} LIMIT 1",
            ident(table)
        )))
        .fetch_optional(&mut *conn)
        .await?;
        next = counter().fetch_one(&mut *conn).await?;
    }
    next.filter(|v| *v > 0)
        .ok_or_else(|| Error::Schema(format!("missing key sequence on {table}")))
}

async fn verify_copy(conn: &mut MySqlConnection, step: &Step, id: i64, lock: bool) -> Result<()> {
    let Some((_, mut check)) = step.row_copy(Dialect::MySql) else {
        return Ok(());
    };
    if lock {
        check.push_str(" FOR UPDATE");
    }
    let mismatch = sqlx::query(AssertSqlSafe(check))
        .fetch_optional(&mut *conn)
        .await?;
    step.verify_copy(id, mismatch.map(crate::db::Row::MySql))
}

async fn verify_fill(conn: &mut MySqlConnection, step: &Step, id: i64) -> Result<()> {
    if let Some((_, check, value)) = step.backfill(Dialect::MySql)
        && sqlx::query(AssertSqlSafe(check))
            .bind(value.as_ref())
            .fetch_optional(&mut *conn)
            .await?
            .is_some()
    {
        return Err(mismatch(id, "MySQL backfill verification failed"));
    }
    verify_copy(conn, step, id, false).await
}

pub(super) async fn execute_step(
    conn: &mut MySqlConnection,
    step: &Step,
    current: &Catalog,
    before: &str,
    id: i64,
    index: usize,
) -> Result<()> {
    if let Some((update, _)) = step.row_copy(Dialect::MySql) {
        // Data committed before a disconnect must not be overwritten. On
        // conflict roll back any rows just filled before attempting the DDL.
        let mut tx = conn.begin().await?;
        sqlx::query(AssertSqlSafe(update)).execute(&mut *tx).await?;
        verify_copy(&mut tx, step, id, false).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
    }
    if let Some((update, _, value)) = step.backfill(Dialect::MySql) {
        // If the process stops here, the next attempt only fills remaining
        // NULLs. Never overwrite another writer's non-null value.
        sqlx::query(AssertSqlSafe(update))
            .bind(value.as_ref())
            .execute(&mut *conn)
            .await?;
        verify_fill(conn, step, id).await?;
    }
    let mut sql = step.sql.clone();
    let mut high = None;
    if let Target::Move(moved) = &step.target {
        if moved.rekey && moved.auto_increment {
            high = Some(next_key(conn, &step.table).await?);
        }
    } else if let Target::DropColumn(column) = &step.target {
        if column.auto_increment {
            high = Some(next_key(conn, &step.table).await?);
        }
    } else if let Target::Keys(keys) = &step.target {
        sql = keys.statement(&step.table, Some(current))?;
        if keys.auto_increment {
            high = Some(next_key(conn, &step.table).await?);
        }
    } else if let Some(primary) = step.edited_key_kind() {
        if primary == Kind::Key {
            high = Some(next_key(conn, &step.table).await?);
        }
        let guarded = match &step.target {
            Target::Transform {
                renamed_indexes, ..
            } if !renamed_indexes.is_empty() => rename::marker(step, current, before, high, false)?,
            Target::Transform { edit, .. } => {
                step.transform_marker(current, before, edit, high, false)?
            }
            Target::Foreign { .. } => foreign::marker(step, current, before, high, false)?,
            Target::Account(_) => account::marker(step, current, before, high, false)?,
            _ => return Err(Error::Internal),
        };
        let (start, end) = step.sql.split_once(&step.marker).ok_or(Error::Internal)?;
        sql = format!("{start}{guarded}{end}");
    } else if matches!(
        step.target,
        Target::Column(_) | Target::Index(_) | Target::ForeignIndex { .. }
    ) {
        let marker = step.addition_marker(current.0.iter(), before, false)?;
        if marker != step.marker {
            sql = sql.replacen(&step.marker, &marker, 1);
        }
    }
    if let Some(next) = high {
        sql.push_str(&format!(", AUTO_INCREMENT={next}"));
    }
    sqlx::query(AssertSqlSafe(sql))
        .execute(&mut *conn)
        .await
        .map_err(|err| match err {
            sqlx::Error::Database(_) => ddl_error(id, index, err),
            _ => Error::CommitUnknown,
        })?;
    if let Some(expected) = high
        && next_key(conn, &step.table).await? < expected
    {
        return Err(mismatch(id, "key sequence moved backwards"));
    }
    Ok(())
}

impl super::super::History {
    pub(in crate::data::migration) async fn check_backfill_mysql(
        self,
        conn: &mut MySqlConnection,
    ) -> Result<()> {
        // The caller discards this dedicated session after one chunk.
        acquire(conn).await?;
        let plan = Plan::compile(self.for_mysql(conn).await?, Dialect::MySql)?;
        let (state, _) = installed_schema(conn, &plan).await?;
        plan.check(&state)
    }
}

async fn inspect(conn: &mut MySqlConnection, plan: &Plan) -> Result<(State, Catalog)> {
    let (state, current) = installed_schema(conn, plan).await?;
    verify_references(conn, plan, &current).await?;
    Ok((state, current))
}

async fn installed_schema(conn: &mut MySqlConnection, plan: &Plan) -> Result<(State, Catalog)> {
    let current = catalog(conn, plan).await?;
    let records: Vec<super::Record> = if current.has_history() {
        sqlx::query_as(READ_HISTORY)
            .fetch_all(&mut *conn)
            .await
            .map_err(|_| mismatch(0, "cannot read history"))?
    } else {
        Vec::new()
    };
    // Reading a running rename or removal's key counter requires this connection.
    // Do not query it for applied migrations or normal writes.
    let mut checkpoint = None;
    if let Some((_, _, _, status, done, _)) = records.last()
        && status == "applying"
        && let Some(batch) = plan.batches.get(records.len() - 1)
        && let Ok(index) = usize::try_from(*done)
        && let Some(step) = batch.steps.get(index)
        && step.object_checkpoint()
    {
        checkpoint = Some(identity::checkpoint(conn, step, &current).await?);
    }
    let state = plan.state(&records, &current, checkpoint)?;
    if state.observed > state.recorded {
        // The DDL committed but the caller may have lost its session before
        // checking either the preserved key or the fill. Repeat both checks.
        let batch = &plan.batches[state.applied];
        let step = &batch.steps(state.reversing)[state.recorded];
        if step.edited_key_kind().is_some() {
            if let Some(previous) = step.saved_counter(&current)?
                && next_key(conn, &step.table).await? < previous
            {
                return Err(mismatch(batch.id, "key sequence moved backwards"));
            }
            // An account proof is checked before the final ALTER and then
            // removed by that same DDL. The live FK is verified above.
            if !matches!(step.target, Target::Account(_)) {
                verify_fill(conn, step, batch.id).await?;
            }
        }
    }
    Ok((state, current))
}

// Enabling foreign_key_checks on a new session does not recheck existing
// data. Check each managed relationship as a whole, including composite keys.
async fn verify_references(
    conn: &mut MySqlConnection,
    plan: &Plan,
    catalog: &Catalog,
) -> Result<()> {
    let mut relations = BTreeMap::new();
    for fact in catalog.0.iter().filter(|fact| fact.kind == "member") {
        let row: serde_json::Value = serde_json::from_str(&fact.detail)?;
        let Some(parent) = row[2].as_str() else {
            continue;
        };
        if row[4] != 1 || !plan.tables.contains(parent) {
            return Err(Error::Schema(format!(
                "unregistered reference from {}",
                fact.table
            )));
        }
        let column = ident(row[1].as_str().ok_or(Error::Storage)?);
        let target = ident(row[3].as_str().ok_or(Error::Storage)?);
        let pair = relations
            .entry((&fact.table, &fact.name, parent.to_owned()))
            .or_insert_with(|| (Vec::new(), Vec::new()));
        pair.0.push(format!("child.{column} IS NOT NULL"));
        pair.1.push(format!("parent.{target}=child.{column}"));
    }
    for ((table, name, parent), (present, pairs)) in relations {
        let sql = format!(
            "SELECT 1 FROM {} AS child WHERE {} AND NOT EXISTS (SELECT 1 FROM {} AS parent WHERE {}) LIMIT 1",
            ident(table),
            present.join(" AND "),
            ident(&parent),
            pairs.join(" AND ")
        );
        if sqlx::query(AssertSqlSafe(sql))
            .fetch_optional(&mut *conn)
            .await?
            .is_some()
        {
            return Err(Error::Schema(format!("broken foreign key {table}.{name}")));
        }
    }
    Ok(())
}

// A lock is scoped to the current database on this server, with a maximum
// name length of 64. The app discards the migration connection on cancellation.
async fn acquire(conn: &mut MySqlConnection) -> Result<()> {
    if conn.is_in_transaction() {
        return Err(Error::Schema(
            "MySQL DDL needs a dedicated connection outside a transaction".into(),
        ));
    }
    let (version, settings): (String, i64) = sqlx::query_as(
        "SELECT VERSION(), CAST(@@foreign_key_checks AND @@autocommit
            AND FIND_IN_SET('ANSI_QUOTES',@@sql_mode)>0
            AND FIND_IN_SET('STRICT_ALL_TABLES',@@sql_mode)>0 AS SIGNED)",
    )
    .fetch_one(&mut *conn)
    .await?;
    let numbers = version
        .split(['.', '-'])
        .take(3)
        .map(|n| n.parse::<u32>().unwrap_or_default())
        .collect::<Vec<_>>();
    if numbers.as_slice() < &[8, 0, 19] || version.contains("MariaDB") || settings != 1 {
        return Err(Error::Schema("MySQL requires utf8mb4_0900_bin, strict mode, ANSI quotes, FK/check enforcement and autocommit".into()));
    }
    let acquired: Option<i64> = sqlx::query_scalar(
        "SELECT CAST(GET_LOCK(SHA2(CONCAT('nuages:',DATABASE()),256),5) AS SIGNED)",
    )
    .fetch_one(conn)
    .await?;
    if acquired != Some(1) {
        return Err(Error::Unavailable);
    }
    Ok(())
}

async fn release<T>(conn: &mut MySqlConnection, result: Result<T>) -> Result<T> {
    let released = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT CAST(RELEASE_LOCK(SHA2(CONCAT('nuages:',DATABASE()),256)) AS SIGNED)",
    )
    .fetch_one(conn)
    .await;
    let value = result?;
    if released? != Some(1) {
        return Err(Error::Unavailable);
    }
    Ok(value)
}

impl Migrations {
    async fn inspect_mysql(&self, conn: &mut MySqlConnection) -> Result<(Plan, State)> {
        let history = self.ready()?;
        acquire(conn).await?;
        let result = async {
            let plan = Plan::compile(history.for_mysql(conn).await?, Dialect::MySql)?;
            let (state, _) = inspect(conn, &plan).await?;
            Ok((plan, state))
        }
        .await;
        release(conn, result).await
    }

    pub(crate) async fn check_mysql(&self, conn: &mut MySqlConnection) -> Result<()> {
        let (plan, state) = self.inspect_mysql(conn).await?;
        plan.check(&state)
    }
    pub(crate) async fn status_mysql(
        &self,
        conn: &mut MySqlConnection,
    ) -> Result<super::super::MigrationStatus> {
        let (plan, state) = self.inspect_mysql(conn).await?;
        Ok(plan.status(&state))
    }
    pub(crate) async fn plan_mysql(&self, conn: &mut MySqlConnection) -> Result<(String, bool)> {
        self.preview_mysql(conn, false).await
    }
    pub(crate) async fn plan_reverse_mysql(&self, conn: &mut MySqlConnection) -> Result<String> {
        Ok(self.preview_mysql(conn, true).await?.0)
    }
    async fn preview_mysql(
        &self,
        conn: &mut MySqlConnection,
        reverse: bool,
    ) -> Result<(String, bool)> {
        let history = self.ready()?;
        acquire(conn).await?;
        let result = async {
            let plan = Plan::compile(history.for_mysql(conn).await?, Dialect::MySql)?;
            let (state, current) = inspect(conn, &plan).await?;
            if let Some(batch) = plan.pending(&state, reverse)?.first() {
                super::mysql_keys::validate_guards(batch.steps(reverse), &current)?;
                identity::check_owners(conn, batch).await?;
                foreign::preflight(conn, batch).await?;
                account::preflight(conn, batch, state.observed).await?;
                key_journal::preflight(conn, batch, reverse).await?;
                if !reverse && let Some((program, schema)) = &batch.data {
                    let db = super::super::Historical::mysql(conn, schema, &program.models);
                    program.check_rows(db).await?;
                }
            }
            Ok((plan.plan(&state, reverse)?, !reverse && plan.reaches_tip()))
        }
        .await;
        release(conn, result).await
    }
    pub(crate) async fn apply_mysql(&self, conn: &mut MySqlConnection) -> Result<(usize, bool)> {
        self.run_mysql(conn, false).await
    }
    pub(crate) async fn revert_mysql(&self, conn: &mut MySqlConnection) -> Result<usize> {
        Ok(self.run_mysql(conn, true).await?.0)
    }
    async fn run_mysql(&self, conn: &mut MySqlConnection, reverse: bool) -> Result<(usize, bool)> {
        let history = self.ready()?;
        acquire(conn).await?;
        let result = async {
            let plan = Plan::compile(history.for_mysql(conn).await?, Dialect::MySql)?;
            let count = apply(conn, &plan, reverse).await?;
            Ok((count, !reverse && plan.reaches_tip()))
        }
        .await;
        release(conn, result).await
    }
}

pub(super) async fn advance(
    conn: &mut MySqlConnection,
    id: i64,
    done: usize,
    last: bool,
    catalog: &Catalog,
) -> Result<()> {
    advance_with_hash(conn, id, done, last, catalog.hash()?).await
}

async fn advance_with_hash(
    conn: &mut MySqlConnection,
    id: i64,
    done: usize,
    last: bool,
    proof: String,
) -> Result<()> {
    let result = sqlx::query(
        "UPDATE nuages_migrations SET status=?,completed_steps=?,catalog_checksum=?,
            applied_at=IF(?,UNIX_TIMESTAMP(),NULL)
        WHERE id=? AND status='applying' AND completed_steps=?",
    )
    .bind(if last { "applied" } else { "applying" })
    .bind(done as i64)
    .bind(proof)
    .bind(last)
    .bind(id)
    .bind(done as i64 - 1)
    .execute(conn)
    .await?;
    if result.rows_affected() != 1 {
        return Err(mismatch(id, "journal changed during apply"));
    }
    Ok(())
}

// DDL commits between steps. Before marking the whole batch complete,
// recheck *all* copied columns, including previously recorded ones. A full
// locking scan at REPEATABLE READ holds InnoDB record and gap locks through
// the journal update, preventing a writer slipping past the final check.
pub(super) async fn record_progress(
    conn: &mut MySqlConnection,
    batch: &super::plan::Batch,
    done: usize,
    current: &Catalog,
) -> Result<()> {
    let last = done == batch.steps.len();
    if !last && matches!(batch.steps[done].target, Target::Move(_)) {
        let proof = identity::before(conn, &batch.steps[done], current).await?;
        return advance_with_hash(conn, batch.id, done, false, proof).await;
    }
    if last && !batch.owners.is_empty() {
        // The DDL is already durable. Ownership and the final journal
        // update must become visible together, including after a restart.
        let mut tx = conn.begin().await?;
        for owner in &batch.owners {
            let Some(update) = &owner.update else {
                continue;
            };
            sqlx::query(AssertSqlSafe(update.as_str()))
                .bind(&owner.to)
                .bind(&owner.from)
                .execute(&mut *tx)
                .await?;
        }
        advance(&mut tx, batch.id, done, true, current).await?;
        return tx.commit().await.map_err(|_| Error::CommitUnknown);
    }
    if !last
        || !batch.steps.iter().any(|s| {
            matches!(
                s.target,
                Target::Transform {
                    edit: Edit::Copy { .. },
                    ..
                }
            )
        })
    {
        return advance(conn, batch.id, done, last, current).await;
    }
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *conn)
        .await?;
    let mut tx = conn.begin().await?;
    for step in &batch.steps {
        verify_copy(&mut tx, step, batch.id, true).await?;
    }
    advance(&mut tx, batch.id, done, true, current).await?;
    tx.commit().await.map_err(|_| Error::CommitUnknown)
}

async fn record_applied(
    conn: &mut MySqlConnection,
    batch: &super::plan::Batch,
    current: &Catalog,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO nuages_migrations
                 (id,checksum,ddl_checksum,status,completed_steps,catalog_checksum,applied_at)
                 VALUES (?,?,?,'applied',?,?,UNIX_TIMESTAMP())",
    )
    .bind(batch.id)
    .bind(&batch.checksum)
    .bind(&batch.ddl_checksum)
    .bind(batch.step_count() as i64)
    .bind(current.hash()?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

async fn apply(conn: &mut MySqlConnection, plan: &Plan, reverse: bool) -> Result<usize> {
    let (state, mut current) = inspect(conn, plan).await?;
    let pending = plan.pending(&state, reverse)?;
    let Some(last) = pending.last() else {
        return Ok(0);
    };
    let target = plan.installed_count(last) - usize::from(reverse);
    if !state.installed {
        sqlx::query(AssertSqlSafe(plan.history_ddl()))
            .execute(&mut *conn)
            .await?;
        current = catalog(conn, plan).await?;
    }
    for (i, &batch) in pending.iter().enumerate() {
        if batch.join || batch.data.is_some() {
            // A join has no DDL. A callback can issue only bound DML.
            // Both can journal their complete effect in one transaction.
            let mut tx = conn.begin().await?;
            if let Some((program, schema)) = &batch.data {
                let db = super::super::Historical::mysql(&mut tx, schema, &program.models);
                program.run(db, reverse).await?;
            }
            if reverse {
                let removed = sqlx::query(
                    "DELETE FROM nuages_migrations WHERE id=? AND checksum=? AND status='applied'",
                )
                .bind(batch.id)
                .bind(&batch.checksum)
                .execute(&mut *tx)
                .await?;
                if removed.rows_affected() != 1 {
                    return Err(mismatch(
                        batch.id,
                        "journal changed during migration revert",
                    ));
                }
            } else {
                record_applied(&mut tx, batch, &current).await?;
            }
            tx.commit().await.map_err(|_| Error::CommitUnknown)?;
            continue;
        }
        if batch.steps.is_empty() {
            // A label-only migration has no DDL boundary to journal.
            record_applied(conn, batch, &current).await?;
            continue;
        }
        if !batch.inverse.is_empty() {
            super::mysql_keys::validate_guards(batch.steps(reverse), &current)?;
            let resume = (i == 0 && state.running).then_some(&state);
            key_journal::run(conn, plan, batch, reverse, &mut current, resume).await?;
            continue;
        }
        // Even an applying journal record must wait until this entire
        // batch's new lower bounds have been checked against the live rows.
        for check in &batch.minimum_checks {
            if sqlx::query(AssertSqlSafe(check.sql.as_str()))
                .fetch_optional(&mut *conn)
                .await?
                .is_some()
            {
                return Err(Error::Schema(format!(
                    "migration {}: {}",
                    batch.id, check.violation
                )));
            }
        }
        identity::check_owners(conn, batch).await?;
        foreign::preflight(conn, batch).await?;
        account::preflight(conn, batch, if i == 0 { state.observed } else { 0 }).await?;
        // Validate all conversions before the first implicit commit, also
        // when resuming an unfinished migration.
        key_journal::preflight(conn, batch, false).await?;
        let skip = if i == 0 && state.running {
            if state.observed > state.recorded {
                // Crash between a successful DDL and its completion update.
                record_progress(conn, batch, state.observed, &current).await?;
            }
            state.observed
        } else {
            sqlx::query(
                "INSERT INTO nuages_migrations
                (id,checksum,ddl_checksum,status,completed_steps,catalog_checksum)
                VALUES (?,?,?,'applying',0,?)",
            )
            .bind(batch.id)
            .bind(&batch.checksum)
            .bind(&batch.ddl_checksum)
            .bind(identity::before(conn, &batch.steps[0], &current).await?)
            .execute(&mut *conn)
            .await?;
            0
        };
        for (index, step) in batch.steps.iter().enumerate().skip(skip) {
            let before = identity::before(conn, step, &current).await?;
            if let Err(error) = execute_step(conn, step, &current, &before, batch.id, index).await {
                if matches!(error, Error::Schema(_)) {
                    // A writer may have inserted an invalid value after the probe.
                    key_journal::preflight(conn, batch, false).await?;
                }
                return Err(error);
            }
            current = catalog(conn, plan).await?;
            let complete = if step.object_checkpoint() {
                let (proof, changed) = identity::checkpoint(conn, step, &current).await?;
                changed && proof == before
            } else {
                step.completed(&current, &before, &batch.created)?
            };
            if !complete {
                return Err(mismatch(batch.id, "DDL completion could not be verified"));
            }
            record_progress(conn, batch, index + 1, &current).await?;
        }
    }
    let (installed, _) = inspect(conn, plan).await?;
    // inspect also checks the resulting catalog against its journal.
    if installed.applied != target || installed.running {
        return Err(mismatch(last.id, "migration target was not reached"));
    }
    Ok(pending.len())
}
