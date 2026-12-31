//! This is a storage draft, never a policy declaration. Keep physical names
//! intact unless the derive supplies the exact suffix for a typed reference.
use super::{
    Column, Dialect, DraftStatus, DraftTable, Error, ForeignKey, ModelDraft, Result, Table,
    inspection,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn identifier(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) fn reserved(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("nuages_") || name.starts_with("sqlite_")
}

pub(super) fn field_name(s: &str) -> bool {
    // The model derive does not accept raw identifiers or a separate
    // physical column name. Do not invent a field that would read another
    // column from the existing table.
    const KEYWORDS: &str = "as break const continue crate else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while async await dyn abstract become box do final gen macro override priv try typeof unsized virtual yield _";
    identifier(s)
        && !s.as_bytes()[0].is_ascii_digit()
        && !KEYWORDS.split_whitespace().any(|word| word == s)
}

fn type_name(name: &str, taken: &mut BTreeSet<String>) -> String {
    let mut base = String::new();
    for part in name.split('_').filter(|p| !p.is_empty()) {
        base.push_str(&part[..1].to_ascii_uppercase());
        base.push_str(&part[1..]);
    }
    if !field_name(&base)
        || matches!(
            base.as_str(),
            "Option"
                | "Some"
                | "None"
                | "Ok"
                | "Err"
                | "String"
                | "Binary"
                | "Vec"
                | "Default"
                | "Result"
                | "Key"
                | "Ref"
                | "Model"
                | "CompositeModel"
                | "OneToOne"
                | "User"
                | "App"
                | "PgArray"
                | "PgRange"
                | "Date"
                | "QuerySet"
                | "Entity"
                | "Error"
        )
    {
        base.insert_str(0, "Legacy");
    }
    let mut name = base.clone();
    let mut n = 1;
    // Each derive also declares two public input types.
    while ["", "Create", "Patch"]
        .iter()
        .any(|suffix| taken.contains(&format!("{name}{suffix}")))
    {
        n += 1;
        name = format!("{base}{n}");
    }
    for suffix in ["", "Create", "Patch"] {
        taken.insert(format!("{name}{suffix}"));
    }
    name
}

fn relation<'a>(
    fk: &'a ForeignKey,
    column: &Column,
    types: &'a BTreeMap<&str, String>,
    used: &BTreeSet<String>,
) -> Option<(&'a str, &'a str, &'static str)> {
    if fk.external || fk.columns.len() != 1 || fk.target_columns != ["id"] {
        return None;
    }
    let target = types.get(fk.target.as_str())?;
    let name = fk.columns[0].strip_suffix("_id")?;
    if !field_name(name) || used.contains(&name.to_ascii_uppercase()) {
        return None;
    }
    let action = match fk.on_delete.as_str() {
        "RESTRICT" | "NO ACTION" => "Restrict",
        "SET NULL" if column.nullable => "SetNull",
        "CASCADE" => "Cascade",
        _ => return None,
    };
    Some((name, target, action))
}

fn model(
    name: &str,
    table: &Table,
    dialect: Dialect,
    types: &BTreeMap<&str, String>,
    scalar_targets: &BTreeMap<&str, String>,
    draft: &mut ModelDraft,
) -> Result<()> {
    let model = &types[name];
    let mut primary = table
        .columns
        .iter()
        .filter_map(|column| {
            column
                .primary_key
                .map(|position| (position, column.name.as_str()))
        })
        .collect::<Vec<_>>();
    primary.sort_unstable_by_key(|(position, _)| *position);
    let composite = primary.len() > 1;
    let mut used = table
        .columns
        .iter()
        .map(|c| c.name.to_ascii_uppercase())
        .collect::<BTreeSet<_>>();
    let mut fields = BTreeMap::new();
    let mut body = String::new();
    for col in &table.columns {
        let mut rust_name = col.name.as_str();
        let mut attrs = vec![];
        let mut ty = col.scalar(dialect).ok_or(Error::Storage)?.to_owned();
        if let Some(n) = col.max_len.filter(|_| ty == "String") {
            attrs.push(format!("max_len = {n}"));
        }
        let mut fks = table
            .references
            .iter()
            .filter(|fk| fk.columns.contains(&col.name));
        if let Some(fk) = fks.next() {
            if ty == "i64"
                && col.name != "id"
                && fks.next().is_none()
                && let Some((field, other, action)) = relation(fk, col, scalar_targets, &used)
            {
                rust_name = field;
                used.insert(field.to_ascii_uppercase());
                ty = format!("Ref<{other}>");
                attrs.push(format!("on_delete = {action}"));
                if fk.on_delete == "NO ACTION"
                    || !matches!(fk.on_update.as_str(), "NO ACTION" | "RESTRICT")
                {
                    draft.warnings.push(format!("{name}.{}: review reference timing and update rules before adopting the model",col.name));
                }
            } else {
                draft.warnings.push(format!("{name}.{}: kept the physical scalar. Select both tables and review the foreign key and delete rule",col.name));
            }
        }
        if col.name == "id" && !composite {
            ty = "Key<Self>".into();
            if !col.identity {
                draft.warnings.push(format!(
                    "{name}.id: automatic key generation is not confirmed"
                ));
            }
        } else if col.has_default {
            draft
                .warnings
                .push(format!("{name}.{}: database default omitted", col.name));
        }
        if col.nullable {
            ty = format!("Option<{ty}>");
        }
        fields.insert(col.name.as_str(), rust_name);
        if !attrs.is_empty() {
            body.push_str(&format!("    #[column({})]\n", attrs.join(", ")));
        }
        body.push_str(&format!("    pub {rust_name}: {ty},\n"));
    }
    let mut keys = BTreeMap::new();
    let binary = table
        .columns
        .iter()
        .filter(|c| c.scalar(dialect) == Some("Binary"))
        .map(|c| c.name.as_str())
        .collect::<BTreeSet<_>>();
    for index in &table.indexes {
        if index
            .columns
            .iter()
            .any(|name| binary.contains(name.as_str()))
        {
            draft
                .warnings
                .push(format!("{name}: omitted an index on binary data"));
            continue;
        }
        let mut seen = BTreeSet::new();
        let cols = index
            .columns
            .iter()
            .map(|s| fields.get(s.as_str()).copied())
            .collect::<Option<Vec<_>>>();
        if let Some(cols) = cols
            && !cols.is_empty()
            && index.plain
            && cols.iter().all(|c| seen.insert(*c))
        {
            let unique = keys.entry(cols).or_insert(false);
            *unique |= index.unique;
        } else {
            draft.warnings.push(format!(
                "{name}: omitted an index that cannot be expressed as ordinary ascending columns"
            ));
        }
    }
    let mut attrs = format!("name = \"legacy.{model}\", table = \"{name}\"");
    if composite {
        let members = primary
            .into_iter()
            .map(|(_, column)| fields[column])
            .collect::<Vec<_>>();
        attrs.push_str(&format!(", primary_key({})", members.join(", ")));
        keys.remove(&members);
    }
    for (columns, unique) in keys {
        let kind = if unique { "unique" } else { "index" };
        attrs.push_str(&format!(", {kind}({})", columns.join(", ")));
    }
    draft.source.push_str(&format!(
        "\n#[derive(Model)]\n#[model({attrs})]\npub struct {model} {{\n{body}}}\n"
    ));
    Ok(())
}

pub(super) fn render(
    dialect: Dialect,
    catalog: &BTreeMap<String, Table>,
    requested: &[&str],
) -> Result<ModelDraft> {
    let mut draft = ModelDraft {
        source: String::new(),
        warnings: vec![],
        tables: vec![],
    };
    let selection = requested.iter().copied().collect::<BTreeSet<_>>();
    for name in &selection {
        if !identifier(name) || reserved(name) {
            return Err(Error::Invalid("expected a non-reserved ASCII table name"));
        }
        if !catalog.contains_key(*name) {
            draft
                .tables
                .push(DraftTable::skipped(Some(name), inspection::MISSING));
        }
    }
    let mut types = BTreeMap::new();
    let mut taken = BTreeSet::new();
    for (i, (name, table)) in catalog.iter().enumerate() {
        if reserved(name) || (!selection.is_empty() && !selection.contains(name.as_str())) {
            continue;
        }
        let mut result = DraftTable::inspect(dialect, name, table);
        if let Some(why) = result.issue {
            let label = result
                .table
                .clone()
                .unwrap_or_else(|| format!("table {}", i + 1));
            draft
                .warnings
                .push(format!("Skipped {label}. {}", why.message));
        }
        for column in &result.columns {
            let label = column
                .name
                .clone()
                .unwrap_or_else(|| format!("column {}", column.position));
            for why in [column.issue, column.caution].into_iter().flatten() {
                draft
                    .warnings
                    .push(format!("{name}.{label}: {}", why.message));
            }
        }
        if result.status == DraftStatus::Generated {
            let model = type_name(name, &mut taken);
            types.insert(name.as_str(), model.clone());
            result.model = Some(model);
        }
        draft.tables.push(result);
    }
    if !types.is_empty() {
        draft.source.push_str("// Draft for read-only access. Verify keys, checks, collations and field semantics.\n// Review the meaning of encoded dates, decimals, revisions and flags.\nuse nuages::prelude::*;\n");
    }
    // A multi-column target has no scalar object identity. Do not emit
    // Ref<T> for an FK that happens to point to its separate id column.
    let scalar_targets = types
        .iter()
        .filter(|(name, _)| {
            catalog[**name]
                .columns
                .iter()
                .filter(|column| column.primary_key.is_some())
                .count()
                == 1
        })
        .map(|(&name, model)| (name, model.clone()))
        .collect();
    for name in types.keys() {
        model(
            name,
            &catalog[*name],
            dialect,
            &types,
            &scalar_targets,
            &mut draft,
        )?;
    }
    Ok(draft)
}
