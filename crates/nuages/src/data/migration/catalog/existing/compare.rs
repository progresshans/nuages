//! Compare the parts of a physical table that affect this mapping. The
//! generated draft intentionally leaves unknown CHECK expressions and
//! database defaults out of Rust. Never turn this comparison into a
//! migration fingerprint or a claim about the contents of a row.
use super::{ExistingComparison, Result, Schema, Table, native::Layout};
use crate::{
    data::{Kind, OnDelete, catalog},
    db::Dialect,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn models(
    dialect: Dialect,
    expected: &Schema,
    actual: &BTreeMap<String, catalog::Table>,
    partial: &BTreeSet<&str>,
    native: Option<&Layout>,
) -> Result<ExistingComparison> {
    let mut report = ExistingComparison::default();
    for table in expected.models.values() {
        let Some(found) = actual.get(&table.name).filter(|t| t.base_table) else {
            report
                .differences
                .push(format!("{}: ordinary table not found", table.name));
            continue;
        };
        columns(
            &mut report,
            dialect,
            table,
            found,
            partial.contains(table.name.as_str()),
            native.filter(|layout| layout.table == table.name),
        );
        links(&mut report, expected, table, found)?;
        keys(&mut report, table, found);
    }
    Ok(report)
}

fn columns(
    report: &mut ExistingComparison,
    dialect: Dialect,
    table: &Table,
    found: &catalog::Table,
    partial: bool,
    native: Option<&Layout>,
) {
    let name = &table.name;
    let mut unmatched = found
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect::<BTreeMap<_, _>>();
    for expected in &table.columns {
        let field = format!("{name}.{}", expected.name);
        let Some(column) = unmatched.remove(expected.name.as_str()) else {
            report.differences.push(format!("{field}: missing column"));
            continue;
        };
        let primary_position = if table.primary.is_empty() {
            expected.kind.is_key().then_some(1)
        } else {
            table
                .primary
                .iter()
                .position(|key| key == &expected.name)
                .map(|i| i + 1)
        };
        if column.primary_key != primary_position {
            report
                .differences
                .push(format!("{field}: primary key mismatch"));
        }
        if column.nullable != expected.nullable {
            report
                .differences
                .push(format!("{field}: nullability mismatch"));
        }
        let native_bool = expected.kind == Kind::Bool && column.scalar(dialect) == Some("bool");
        let physical = match expected.kind {
            Kind::Binary => "Binary",
            Kind::Float => "f64",
            Kind::Bool if native_bool => "bool",
            Kind::Pg(kind) => kind.rust_type(),
            Kind::WideDecimal { .. }
            | Kind::Text
            | Kind::Document
            | Kind::UuidKey
            | Kind::UuidRef => "String",
            _ => "i64",
        };
        let adapter = native.and_then(|layout| layout.fields.get(expected.name.as_str()));
        if let Some(adapter) = adapter {
            if let Err(detail) = adapter.check(dialect, column) {
                report.differences.push(format!("{field}: {detail}"));
            }
        } else if column.scalar(dialect) != Some(physical) {
            report.differences.push(format!(
                "{field}: incompatible storage for {physical}, found {}",
                catalog::inspection::storage(column)
            ));
        } else if let Some(note) = catalog::inspection::caution(column, dialect) {
            report.warnings.push(format!("{field}: {}", note.message));
        }
        if column.identity && !expected.kind.is_key()
            || (column.generated && expected.generated.is_none())
        {
            report
                .differences
                .push(format!("{field}: unexpected generated column"));
        } else if expected.generated.is_some() {
            if column.generated {
                // Read-only external mappings know the catalog flag, not
                // whether the engine's expression matches the Rust formula.
                report
                    .warnings
                    .push(format!("{field}: generated expression not compared"));
            } else {
                report
                    .differences
                    .push(format!("{field}: expected a generated column"));
            }
        }
        if let (Some(limit), Some(size)) = (expected.max_len, column.max_len)
            && limit != size
        {
            report
                .differences
                .push(format!("{field}: expected length {limit}, found {size}"));
        }
        if matches!(expected.kind, Kind::UuidKey | Kind::UuidRef)
            && column.max_len.is_some_and(|n| n < 36)
        {
            report
                .differences
                .push(format!("{field}: too short for a textual UUID"));
        }
        if adapter.is_none()
            && !native_bool
            && !matches!(
                expected.kind,
                Kind::Text | Kind::Integer | Kind::Key | Kind::Ref
            )
        {
            report.warnings.push(format!(
                "{field}: the physical type cannot confirm the declared encoding"
            ));
        }
        if expected.max_len.is_some() != column.max_len.is_some() || expected.min.is_some() {
            report
                .warnings
                .push(format!("{field}: value range has not been verified"));
        }
        if column.has_default || expected.default.is_some() || expected.literal_default.is_some() {
            report
                .warnings
                .push(format!("{field}: default not compared"));
        }
    }
    for (column, metadata) in unmatched {
        if partial && metadata.primary_key.is_none() {
            report
                .omitted_columns
                .entry(name.clone())
                .or_default()
                .push(column.to_owned());
            report
                .warnings
                .push(format!("{name}: omitted column {column:?} in partial read"));
        } else {
            report
                .differences
                .push(format!("{name}: unexpected column {column:?}"));
        }
    }
    if !table.checks.is_empty() {
        report
            .warnings
            .push(format!("{name}: CHECK expressions not compared"));
    }
}

fn links(
    report: &mut ExistingComparison,
    expected: &Schema,
    table: &Table,
    found: &catalog::Table,
) -> Result<()> {
    let mut used = BTreeSet::new();
    for field in &table.columns {
        let Some(target) = field.target.as_deref() else {
            continue;
        };
        let mut local = Vec::new();
        let mut remote = Vec::new();
        if let Some((scope, parent)) = expected.scope_pair(table, field)? {
            local.push(scope);
            remote.push(parent);
        }
        local.push(field.name.as_str());
        remote.push("id");
        let mut matches = found
            .references
            .iter()
            .enumerate()
            .filter(|(_, fk)| fk.columns == local);
        let slot = format!("{}.{}", table.name, field.name);
        let Some((index, fk)) = matches.next() else {
            report
                .differences
                .push(format!("{slot}: missing foreign key to {target}"));
            continue;
        };
        used.insert(index);
        if matches.next().is_some()
            || fk.external
            || fk.target != target
            || fk.target_columns != remote
        {
            report
                .differences
                .push(format!("{slot}: foreign key target mismatch"));
        }
        let compatible = matches!(
            (field.on_delete, fk.on_delete.as_str()),
            (Some(OnDelete::Restrict), "RESTRICT" | "NO ACTION")
                | (Some(OnDelete::Cascade), "CASCADE")
                | (Some(OnDelete::SetNull), "SET NULL")
        );
        if !compatible {
            report
                .differences
                .push(format!("{slot}: delete rule mismatch"));
        }
        if fk.on_delete == "NO ACTION" || !matches!(fk.on_update.as_str(), "NO ACTION" | "RESTRICT")
        {
            report.warnings.push(format!(
                "{slot}: review foreign key timing and update rules"
            ));
        }
    }
    if used.len() != found.references.len() {
        report.warnings.push(format!(
            "{}: additional foreign keys are not mapped as relationships",
            table.name
        ));
    }
    Ok(())
}

fn keys(report: &mut ExistingComparison, table: &Table, found: &catalog::Table) {
    // A partial external index cannot be verified from key columns alone.
    // Only managed installations have the expected DDL fingerprint.
    if !table.conditional_unique.is_empty() {
        report.differences.push(format!(
            "{}: external conditional unique predicates cannot be verified",
            table.name
        ));
    }
    let mut required = BTreeSet::new();
    for field in &table.columns {
        if field.unique {
            required.insert((std::slice::from_ref(&field.name), true));
        }
    }
    for columns in &table.unique {
        required.insert((columns.as_slice(), true));
    }
    for columns in &table.indexes {
        required.insert((columns.as_slice(), false));
    }
    for idx in &found.indexes {
        if !idx.plain || !required.remove(&(idx.columns.as_slice(), idx.unique)) {
            // InnoDB may add a supporting index for a foreign key. It
            // cannot satisfy an unrelated unique or ordered key declaration.
            report
                .warnings
                .push(format!("{}: unmapped index {:?}", table.name, idx.name));
        }
    }
    for (columns, unique) in required {
        let kind = if unique { "unique key" } else { "index" };
        report.differences.push(format!(
            "{}: missing {kind} ({})",
            table.name,
            columns.join(", ")
        ));
    }
}
