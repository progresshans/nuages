//! Explicit transformations only. A removed column and a similarly named
//! addition never imply a rename. The persisted edits, not the current app,
//! tell a fresh installation how to replay the transition.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    Change, FillKind, Migration, Migrations, Model, Schema, Table,
    schema::{Column, ident},
};
use crate::{Error, Result, data::Kind};
use serde::{Deserialize, Serialize};

/// A decision made once when creating migration history. After reviewing and
/// committing the generated file, use the normal plan/apply/status commands.
pub struct Upgrade {
    model: String,
    action: Action,
}

enum Action {
    DropColumn { field: String },
    DropTable,
    Column(Edit),
    RenameModel { from: String },
}

impl Upgrade {
    /// Permanently discard the old Rust field, including a reference's stored
    /// key. Use the new model and record one removal per file. Remove dependent
    /// model indexes and checks first. Apply only after reconciling the data,
    /// taking a backup and stopping old writers.
    pub fn drop_column<M: Model>(field: &str) -> Self {
        Self::drop_column_on(M::NAME, field)
    }

    fn drop_column_on(model: &str, field: &str) -> Self {
        Self {
            model: model.into(),
            action: Action::DropColumn {
                field: field.into(),
            },
        }
    }

    /// Permanently remove a table and all of its data. Pass the exact former
    /// model label, including its namespace. Remove inbound references and
    /// detach owned files before applying. There is no automatic reverse.
    pub fn drop_table(model: &str) -> Self {
        Self {
            model: model.into(),
            action: Action::DropTable,
        }
    }

    /// Preserve a stored model while changing its registered label, table, or both.
    /// Supply the exact old label (including its application). For a table-only
    /// rename this is also the new label. Write this migration on its own.
    pub fn rename_model<M: Model>(from: &str) -> Self {
        Self::rename_model_on(M::NAME, from)
    }

    fn rename_model_on(model: &'static str, from: &str) -> Self {
        Self {
            model: model.into(),
            action: Action::RenameModel { from: from.into() },
        }
    }

    /// Convert a restricted `Ref<Legacy>` into `UuidRef<Public>` on the same
    /// logical field. First deploy and apply Accounts::prepare_uuid_identity.
    /// Pause writers for this migration. Declare every affected field together
    /// and keep all other storage and key definitions unchanged.
    pub fn account_uuid<M: Model>(field: &str) -> Self {
        Self {
            model: M::NAME.into(),
            action: Action::Column(Edit::AccountUuid {
                column: format!("{field}_id"),
            }),
        }
    }

    /// Add, remove or retarget one restricted FK on an existing physical
    /// column (e.g. `"venue_id"` for `venue: Ref<Venue>`). Keep nullability
    /// unchanged and record the change in its own file. All models must
    /// already exist, either unscoped or scoped to the same organization.
    ///
    /// Attach or detach an ordinary integer with at most an exact
    /// (scope, reference) index. To retarget, change only the parent model
    /// of a `Ref` or `UuidRef` without changing key type. The new parent
    /// must already have the same IDs. No values are converted or remapped.
    pub fn foreign_key<M: Model>(column: &str) -> Self {
        Self::foreign_key_on(M::NAME, column)
    }

    fn foreign_key_on(model: &'static str, column: &str) -> Self {
        Self {
            model: model.into(),
            action: Action::Column(Edit::ForeignKey {
                column: column.into(),
            }),
        }
    }

    /// Rename a scalar or reference, preserving all keys, indexes and rules.
    /// Both arguments are Rust field names; reference columns keep their
    /// generated _id suffix. Primary keys, scope discriminators, revisions
    /// and model CHECK operands must stay unchanged.
    pub fn rename<M: Model>(from: &str, to: &str) -> Self {
        Self::rename_on(M::NAME, from, to)
    }

    fn rename_on(model: &'static str, from: &str, to: &str) -> Self {
        Self {
            model: model.into(),
            action: Action::Column(Edit::Rename {
                from: from.into(),
                to: to.into(),
            }),
        }
    }

    /// Populate a new required text column for existing rows only. The value
    /// is stored in the migration file and must be safe to commit as source.
    pub fn fill<M: Model>(field: &str, value: &str) -> Self {
        Self::fill_on(M::NAME, field, value)
    }

    fn fill_on(model: &'static str, field: &str, value: &str) -> Self {
        Self {
            model: model.into(),
            action: Action::Column(Edit::Fill {
                field: field.into(),
                value: value.into(),
            }),
        }
    }

    /// Populate a new required boolean on existing rows. A default for future
    /// inserts, if desired, is declared separately on the model field.
    pub fn fill_bool<M: Model>(field: &str, value: bool) -> Self {
        Self::fill_bool_on(M::NAME, field, value)
    }

    fn fill_bool_on(model: &'static str, field: &str, value: bool) -> Self {
        Self {
            model: model.into(),
            action: Action::Column(Edit::FillBool {
                field: field.into(),
                value,
            }),
        }
    }

    /// Copy each existing required i64 into a new required i64 or decimal
    /// string field, preserving the source. No default or ongoing sync is
    /// installed. Pause writers during the migration and write both fields
    /// on new inserts. The string must fit all signed 64-bit values.
    pub fn copy<M: Model>(from: &str, to: &str) -> Self {
        Self {
            model: M::NAME.into(),
            action: Action::Column(Edit::Copy {
                from: from.into(),
                to: to.into(),
            }),
        }
    }

    /// Increase or remove the length limit of an unindexed text field.
    /// The old and new limits are read from the two schema snapshots.
    pub fn widen<M: Model>(field: &str) -> Self {
        Self::widen_on(M::NAME, field)
    }

    fn widen_on(model: &str, field: &str) -> Self {
        Self {
            model: model.into(),
            action: Action::Column(Edit::Widen {
                field: field.into(),
            }),
        }
    }

    /// Introduce or reduce a text length limit. Existing values must fit in
    /// characters, including trailing spaces. No truncation or default fill.
    pub fn narrow<M: Model>(field: &str) -> Self {
        Self {
            model: M::NAME.into(),
            action: Action::Column(Edit::Narrow {
                field: field.into(),
            }),
        }
    }

    /// Change the total digits of a decimal without changing the scale.
    /// Store a new scale in a separate column using a data migration.
    pub fn precision<M: Model>(field: &str) -> Self {
        Self {
            model: M::NAME.into(),
            action: Action::Column(Edit::Precision {
                field: field.into(),
            }),
        }
    }

    /// Add, replace or remove an integer minimum according to the model.
    /// Existing values must already satisfy the proposed lower bound.
    pub fn minimum<M: Model>(field: &str) -> Self {
        Self {
            model: M::NAME.into(),
            action: Action::Column(Edit::Minimum {
                field: field.into(),
            }),
        }
    }

    /// Interpret an ordinary i64 as the new field's exact storage units.
    /// Use only when the old values already represent scaled decimal units,
    /// days since 1970-01-01, microseconds since midnight, or microseconds
    /// since the Unix epoch (UTC). No scaling or time-zone conversion occurs.
    /// The migration checks every value and preserves NULL. Remove indexes,
    /// defaults and minimums separately before changing the field type.
    pub fn from_units<M: Model>(field: &str) -> Self {
        Self {
            model: M::NAME.into(),
            action: Action::Column(Edit::FromUnits {
                field: field.into(),
            }),
        }
    }

    /// Expose a decimal, date, local time or UTC timestamp as its existing
    /// i64 storage units. This forward migration removes the type's range
    /// check. Pause writers until the application uses the new field type.
    pub fn to_units<M: Model>(field: &str) -> Self {
        Self {
            model: M::NAME.into(),
            action: Action::Column(Edit::ToUnits {
                field: field.into(),
            }),
        }
    }

    /// Change a boolean column's insert default. Existing values, including
    /// NULL, are preserved.
    pub fn bool_default<M: Model>(field: &str) -> Self {
        Self {
            model: M::NAME.into(),
            action: Action::Column(Edit::BoolDefault {
                field: field.into(),
            }),
        }
    }

    /// Add, replace or remove a constant integer/text default or a database
    /// clock expression on an existing column. Preserve existing values.
    pub fn literal_default<M: Model>(field: &str) -> Self {
        Self {
            model: M::NAME.into(),
            action: Action::Column(Edit::LiteralDefault {
                field: field.into(),
            }),
        }
    }

    /// Change whether an ordinary text, integer, boolean, decimal, date,
    /// local time or UTC timestamp field permits SQL NULL. The two
    /// recorded models determine the direction.
    /// Keep defaults and field checks unchanged. Remove any index, unique key
    /// or model CHECK involving this field in a separate migration first.
    ///
    /// Before requiring a value, retire writers that still omit it, complete
    /// any backfill and reconcile the data. This operation reports a row
    /// with a missing value and never fills one, even if a default exists.
    pub fn nullability<M: Model>(field: &str) -> Self {
        Self::nullability_on(M::NAME, field)
    }

    fn nullability_on(model: &str, field: &str) -> Self {
        Self {
            model: model.into(),
            action: Action::Column(Edit::Nullability {
                field: field.into(),
            }),
        }
    }

    /// Populate a new required integer column on existing rows only.
    /// A separate model default, if present, applies to later inserts.
    pub fn fill_integer<M: Model>(field: &str, value: i64) -> Self {
        Self::fill_integer_on(M::NAME, field, value)
    }

    fn fill_integer_on(model: &'static str, field: &str, value: i64) -> Self {
        Self {
            model: model.into(),
            action: Action::Column(Edit::FillInteger {
                field: field.into(),
                value,
            }),
        }
    }
}

impl Migrations {
    // Resolve CLI names exactly once against the registered storage model.
    // All CLI paths use the same typed history comparison below.
    pub(crate) fn registered_name(&self, model: &str) -> Result<&'static str> {
        self.models.iter()
            .find_map(|&(name, _)| (name == model).then_some(name))
            .ok_or_else(|| Error::Schema(format!(
                "unregistered model {model}. Use the exact model name, including the application namespace"
            )))
    }

    // The literal selects an existing Upgrade variant. Both typed Rust
    // callers and the CLI use the same comparison with the prior schema.
    // Never include the literal or a parser's input snippet in diagnostics.
    pub(crate) fn fill(&self, model: &str, field: &str, literal: &str) -> Result<Upgrade> {
        let model = self.registered_name(model)?;
        let invalid = || {
            Error::Schema(format!(
                "{model}.{field}: --fill expects a JSON string, boolean, or signed 64-bit integer"
            ))
        };
        let value = literal
            .parse::<crate::JsonDocument>()
            .map_err(|_| invalid())?;
        Ok(match value.as_value() {
            serde_json::Value::String(text) => Upgrade::fill_on(model, field, text),
            serde_json::Value::Bool(flag) => Upgrade::fill_bool_on(model, field, *flag),
            serde_json::Value::Number(n) => {
                Upgrade::fill_integer_on(model, field, n.as_i64().ok_or_else(invalid)?)
            }
            _ => return Err(invalid()),
        })
    }

    pub(crate) fn drop_column(&self, model: &str, field: &str) -> Result<Upgrade> {
        Ok(Upgrade::drop_column_on(self.registered_name(model)?, field))
    }

    pub(crate) fn widen(&self, model: &str, field: &str) -> Result<Upgrade> {
        Ok(Upgrade::widen_on(self.registered_name(model)?, field))
    }

    pub(crate) fn nullability(&self, model: &str, field: &str, nullable: bool) -> Result<Upgrade> {
        let name = self.registered_name(model)?;
        let schema = self.schema()?;
        let table = schema.models.get(name).ok_or(Error::Internal)?;
        if table.column(field)?.nullable != nullable {
            return Err(Error::Schema(format!(
                "{model}.{field}: --nullability must match the new model declaration"
            )));
        }
        Ok(Upgrade::nullability_on(name, field))
    }

    pub(crate) fn foreign_key(&self, model: &str, column: &str) -> Result<Upgrade> {
        Ok(Upgrade::foreign_key_on(
            self.registered_name(model)?,
            column,
        ))
    }

    pub(crate) fn rename_model(&self, from: &str, to: &str) -> Result<Upgrade> {
        Ok(Upgrade::rename_model_on(self.registered_name(to)?, from))
    }

    pub(crate) fn rename(&self, model: &str, from: &str, to: &str) -> Result<Upgrade> {
        Ok(Upgrade::rename_on(self.registered_name(model)?, from, to))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Edit {
    AccountUuid { column: String },
    ForeignKey { column: String },
    Rename { from: String, to: String },
    Fill { field: String, value: String },
    FillBool { field: String, value: bool },
    Widen { field: String },
    Copy { from: String, to: String },
    Minimum { field: String },
    BoolDefault { field: String },
    LiteralDefault { field: String },
    FillInteger { field: String, value: i64 },
    Nullability { field: String },
    FromUnits { field: String },
    ToUnits { field: String },
    Narrow { field: String },
    Precision { field: String },
}

impl Edit {
    pub fn destination(&self) -> &str {
        match self {
            Self::ForeignKey { column } | Self::AccountUuid { column } => column,
            Self::Rename { to, .. } | Self::Copy { to, .. } => to,
            Self::Fill { field, .. }
            | Self::FillBool { field, .. }
            | Self::Widen { field }
            | Self::Narrow { field }
            | Self::Precision { field }
            | Self::Minimum { field }
            | Self::Nullability { field }
            | Self::BoolDefault { field }
            | Self::LiteralDefault { field }
            | Self::FromUnits { field }
            | Self::ToUnits { field }
            | Self::FillInteger { field, .. } => field,
        }
    }
}

fn invalid(model: &str, reason: &str) -> Error {
    Error::Schema(format!("invalid upgrade for {model}: {reason}"))
}

// Only suggest a literal where the ordinary column transformation can
// accept it. A default on the model applies to future inserts separately.
pub(super) fn missing_fill(model: &str, table: &Table, column: &Column) -> Option<Error> {
    if column.native
        && !column.nullable
        && !table
            .indexes
            .iter()
            .flatten()
            .any(|key| key == &column.name)
    {
        return Some(invalid(
            model,
            "add a nullable native column, convert values and enforce nullability separately",
        ));
    }
    let kind = fill_kind(table, column)?.literal();
    let name = &column.name;
    Some(Error::Schema(format!(
        "{model}.{name} needs a value for existing rows. Review with migrations make --dry-run --fill {model} {name} <{kind}>. A model default applies to future inserts."
    )))
}

pub(super) fn fill_kind(table: &Table, column: &Column) -> Option<FillKind> {
    if column.nullable
        || column.generated.is_some()
        || column.native
        || table
            .indexes
            .iter()
            .flatten()
            .any(|key| key == &column.name)
    {
        return None;
    }
    match non_key(table, &column.name).ok()?.kind {
        Kind::Text => Some(FillKind::Text),
        Kind::Integer => Some(FillKind::Integer),
        Kind::Bool => Some(FillKind::Boolean),
        _ => None,
    }
}

fn ordinary<'a>(table: &'a Table, name: &str, edit: &Edit) -> Result<&'a Column> {
    if matches!(edit, Edit::Rename { .. }) {
        let field = table.column(name)?;
        if field.kind.is_key()
            || table.primary_member(name)
            || field.kind == Kind::Revision
            || table.scope.as_deref() == Some(name)
        {
            return Err(invalid(
                &table.name,
                "cannot rename a primary key, scope or revision",
            ));
        }
        return Ok(field);
    }
    if table.indexes.iter().flatten().any(|key| key == name) {
        return Err(invalid(&table.name, "cannot change an indexed field"));
    }
    if (matches!(edit, Edit::Nullability { .. } | Edit::Precision { .. })
        || matches!(edit, Edit::LiteralDefault { .. })
            && table.column(name)?.kind == Kind::UtcDateTime)
        && matches!(
            table.column(name)?.kind,
            Kind::Date
                | Kind::LocalTime
                | Kind::UtcDateTime
                | Kind::Decimal { .. }
                | Kind::WideDecimal { .. }
        )
    {
        return scalar(table, name);
    }
    non_key(table, name)
}

pub(super) fn non_key<'a>(table: &'a Table, name: &str) -> Result<&'a Column> {
    let column = scalar(table, name)?;
    if !matches!(column.kind, Kind::Integer | Kind::Text | Kind::Bool) {
        return Err(invalid(
            &table.name,
            "expected a text, integer or boolean field",
        ));
    }
    Ok(column)
}

pub(super) fn scalar<'a>(table: &'a Table, name: &str) -> Result<&'a Column> {
    let c = table.column(name)?;
    if c.kind.is_key()
        || table.primary_member(name)
        || c.kind.is_ref()
        || c.kind == Kind::Revision
        || c.unique
        || (c.default.is_some() && c.kind != Kind::Bool)
        || c.target.is_some()
        || c.on_delete.is_some()
        || table.scope.as_deref() == Some(name)
        || table.unique.iter().flatten().any(|key| key == name)
    {
        return Err(invalid(
            &table.name,
            "expected an ordinary field outside keys",
        ));
    }
    Ok(c)
}

pub(super) fn fits_copy(source: &Column, target: &Column) -> bool {
    source.kind == Kind::Integer
        && !source.nullable
        && match target.kind {
            Kind::Integer => target.min.unwrap_or(i64::MIN) <= source.min.unwrap_or(i64::MIN),
            Kind::Text => target.max_len.is_none_or(|n| n >= 20),
            _ => false,
        }
}

// The v3 rewrite and online batches use the same exact decimal rendering.
pub(super) fn copy_expression(driver: crate::db::Dialect, from: &str, kind: Kind) -> String {
    let source = ident(from);
    match kind {
        Kind::Text if driver == crate::db::Dialect::MySql => {
            format!("CAST({source} AS CHAR CHARACTER SET utf8mb4) COLLATE utf8mb4_0900_bin")
        }
        Kind::Text => format!("CAST({source} AS TEXT)"),
        _ => source,
    }
}

fn transform(model: &str, before: &Table, after: &Table, edits: &[Edit]) -> Result<Table> {
    let mut mapped = before.clone();
    let mut destinations = BTreeSet::new();
    for edit in edits {
        let dest = edit.destination();
        let fail = |reason: &str| invalid(&format!("{model}.{dest}"), reason);
        if !destinations.insert(dest) {
            return Err(fail("a field may only have one edit"));
        }
        if !matches!(
            edit,
            Edit::Widen { .. }
                | Edit::Narrow { .. }
                | Edit::Precision { .. }
                | Edit::Minimum { .. }
                | Edit::BoolDefault { .. }
                | Edit::LiteralDefault { .. }
                | Edit::Nullability { .. }
                | Edit::FromUnits { .. }
                | Edit::ToUnits { .. }
        ) && before
            .columns
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(dest))
        {
            return Err(fail("the destination must be a distinct new field"));
        }
        let target = match edit {
            Edit::FromUnits { .. } | Edit::ToUnits { .. } => after.column(dest)?,
            _ => ordinary(after, dest, edit).map_err(|error| {
                if after.columns.iter().any(|c| c.name == dest) {
                    error
                } else {
                    fail("unknown field in the current model. Use the declared field name")
                }
            })?,
        };
        if target.generated.is_some() {
            return Err(fail(
                "a generated column cannot be a transformation destination",
            ));
        }
        if target.native
            && !matches!(
                edit,
                Edit::Rename { .. } | Edit::Nullability { .. } | Edit::BoolDefault { .. }
            )
        {
            return Err(fail(
                "add a nullable native column and convert values in a separate data migration",
            ));
        }
        match edit {
            Edit::ForeignKey { .. } | Edit::AccountUuid { .. } => {
                return Err(fail("record a foreign key change separately"));
            }
            Edit::FromUnits { .. } | Edit::ToUnits { .. } => {
                super::units::transform(before, after, &mut mapped, edit)?;
            }
            Edit::Rename { from, to } => {
                ordinary(before, from, edit)?;
                if after.columns.iter().any(|c| c.name == *from) {
                    return Err(fail("the source of a rename must be removed"));
                }
                let column = mapped
                    .columns
                    .iter_mut()
                    .find(|c| c.name == *from)
                    .ok_or_else(|| fail("a source may only be renamed once"))?;
                column.name = to.clone();
                if column != target {
                    return Err(fail("renaming cannot change the field definition"));
                }
                mapped.rename_keys(from, to);
            }
            Edit::Fill { value, .. } => {
                if target.kind != Kind::Text || target.nullable {
                    return Err(fail("a fill requires a new non-null text field"));
                }
                if value.contains('\0') || target.max_len.is_some_and(|n| value.chars().count() > n)
                {
                    return Err(fail("the fill value violates the field constraints"));
                }
                mapped.columns.push(target.clone());
            }
            Edit::FillBool { .. } => {
                if target.kind != Kind::Bool || target.nullable {
                    return Err(fail("a boolean fill requires a new non-null boolean field"));
                }
                mapped.columns.push(target.clone());
            }
            Edit::FillInteger { value, .. } => {
                if target.kind != Kind::Integer
                    || target.nullable
                    || target.min.is_some_and(|min| *value < min)
                {
                    return Err(fail(
                        "an integer fill requires a new required integer field and a value within its range",
                    ));
                }
                mapped.columns.push(target.clone());
            }
            Edit::Copy { from, .. } => {
                // A secondary index on the source is safe: only its value
                // is read, and the original definition must stay identical.
                let source = non_key(before, from)?;
                if source.kind != Kind::Integer
                    || source.nullable
                    || source != after.column(from)?
                {
                    return Err(fail("copy needs an unchanged required integer source"));
                }
                if target.nullable || !fits_copy(source, target) {
                    return Err(fail(
                        "copy needs a required integer with sufficient range or text of at least 20 characters",
                    ));
                }
                mapped.columns.push(target.clone());
            }
            Edit::Widen { field }
            | Edit::Narrow { field }
            | Edit::Precision { field }
            | Edit::Minimum { field }
            | Edit::BoolDefault { field }
            | Edit::LiteralDefault { field }
            | Edit::Nullability { field } => {
                ordinary(before, field, edit)?;
                let column = mapped
                    .columns
                    .iter_mut()
                    .find(|c| c.name == *field)
                    .ok_or_else(|| fail("the edit requires an existing field"))?;
                match edit {
                    Edit::Widen { .. }
                        if target.kind == Kind::Text
                            && column
                                .max_len
                                .is_some_and(|old| target.max_len.is_none_or(|new| new > old)) =>
                    {
                        column.max_len = target.max_len;
                    }
                    Edit::Narrow { .. }
                        if target.kind == Kind::Text
                            && target
                                .max_len
                                .is_some_and(|new| column.max_len.is_none_or(|old| new < old)) =>
                    {
                        column.max_len = target.max_len;
                    }
                    Edit::Precision { .. } => {
                        let (
                            Kind::Decimal {
                                precision: old,
                                scale,
                            },
                            Kind::Decimal {
                                precision: new,
                                scale: to,
                            },
                        ) = (column.kind, target.kind)
                        else {
                            return Err(fail("precision needs two decimal fields"));
                        };
                        if scale != to {
                            return Err(fail(
                                "a decimal scale change needs a separate column and data migration",
                            ));
                        }
                        if old == new {
                            return Err(fail("unchanged decimal precision"));
                        }
                        column.kind = target.kind;
                    }
                    Edit::Minimum { .. }
                        if target.kind == Kind::Integer && column.min != target.min =>
                    {
                        column.min = target.min;
                    }
                    Edit::BoolDefault { .. }
                        if target.kind == Kind::Bool && column.default != target.default =>
                    {
                        column.default = target.default;
                    }
                    Edit::LiteralDefault { .. }
                        if matches!(
                            target.kind,
                            Kind::Text | Kind::Integer | Kind::UtcDateTime
                        ) && column.literal_default != target.literal_default =>
                    {
                        column.literal_default.clone_from(&target.literal_default);
                    }
                    Edit::Nullability { .. } if column.nullable != target.nullable => {
                        column.nullable = target.nullable;
                    }
                    _ => {
                        return Err(fail(&format!(
                            "invalid or unchanged field rule for {field}"
                        )));
                    }
                }
                if column != target {
                    return Err(fail(&format!(
                        "change other field rules on {field} separately"
                    )));
                }
            }
        }
    }
    Ok(mapped)
}

pub(super) struct MinimumCheck {
    pub sql: String,
    pub violation: String,
}

/// Validate every new minimum before the first change in this migration.
/// The comparison intentionally leaves nullable columns' NULLs alone.
pub(super) fn minimum_checks(entry: &Migration) -> Result<Vec<MinimumCheck>> {
    let mut checks = Vec::new();
    for change in &entry.operations {
        let Change::Transform { model, edits } = change else {
            continue;
        };
        let table = &entry.after.models[model];
        for edit in edits {
            if let Edit::Minimum { field } = edit
                && let Some(min) = table.column(field)?.min
            {
                checks.push(MinimumCheck {
                    sql: format!(
                        "SELECT 1 FROM {} WHERE {} < {min} LIMIT 1",
                        ident(&table.name),
                        ident(field)
                    ),
                    violation: format!("{model}.{field} has values below {min}"),
                });
            }
        }
    }
    Ok(checks)
}

impl Table {
    // Preserve the position of each member within a key. The order of keys
    // in the snapshot is canonical, even when a rename changes their order.
    pub(super) fn rename_keys(&mut self, from: &str, to: &str) {
        for keys in [&mut self.indexes, &mut self.unique] {
            for field in keys
                .iter_mut()
                .flatten()
                .filter(|name| name.as_str() == from)
            {
                *field = to.to_owned();
            }
            keys.sort();
        }
    }
}

pub(super) fn requested(
    before: &Schema,
    after: &mut Schema,
    upgrades: &[Upgrade],
) -> Result<Vec<Change>> {
    if let [upgrade] = upgrades {
        match &upgrade.action {
            Action::DropColumn { field } => {
                return super::removal::requested(before, after, &upgrade.model, Some(field));
            }
            Action::DropTable => {
                return super::removal::requested(before, after, &upgrade.model, None);
            }
            Action::RenameModel { from } => {
                return super::identity::requested(before, after, from, &upgrade.model);
            }
            Action::Column(_) => {}
        }
    }
    // Resolve the logical names exactly once, when authoring. Replay uses
    // the persisted physical columns and does not depend on today's model.
    let mut edits = Vec::with_capacity(upgrades.len());
    for upgrade in upgrades {
        let Action::Column(edit) = &upgrade.action else {
            return Err(Error::Schema(
                "record each model rename or removal in its own migration".into(),
            ));
        };
        let mut edit = edit.clone();
        if let Edit::Rename { from, to } = &mut edit
            && let Some(table) = after.models.get(&upgrade.model)
            && table
                .columns
                .iter()
                .any(|c| c.kind.is_ref() && c.name.strip_suffix("_id") == Some(to.as_str()))
        {
            from.push_str("_id");
            to.push_str("_id");
        }
        edits.push((upgrade.model.as_str(), edit));
    }
    compile(before, after, edits.into_iter())
}

pub(super) fn replay(before: &Schema, after: &Schema, changes: &[Change]) -> Result<bool> {
    let mut normalized = after.clone();
    let edits = changes
        .iter()
        .filter_map(|change| match change {
            Change::Transform { model, edits } => {
                Some(edits.iter().cloned().map(move |e| (model.as_str(), e)))
            }
            _ => None,
        })
        .flatten();
    let expected = compile(before, &mut normalized, edits)?;
    Ok(normalized == *after
        && expected == changes
        && expected
            .iter()
            .any(|c| matches!(c, Change::Transform { .. })))
}

fn validate_dependencies(model: &str, old: &Table, edit: &Edit) -> Result<()> {
    let modified = match edit {
        Edit::Rename { from, .. } => from,
        _ => edit.destination(),
    };
    // Validate the historical key before transforming the comparison
    // snapshot. This also covers account and foreign-key conversions.
    if old.primary_member(modified) {
        return Err(invalid(
            model,
            "cannot edit a composite primary key member in place",
        ));
    }
    if old.columns.iter().any(|column| {
        column
            .generated
            .as_ref()
            .is_some_and(|expr| expr.uses(modified))
            && matches!(
                edit,
                Edit::Rename { .. } | Edit::FromUnits { .. } | Edit::ToUnits { .. }
            )
    }) {
        return Err(invalid(
            model,
            "remove the generated column before renaming or converting its source",
        ));
    }
    if old.conditional_uses(modified) {
        return Err(invalid(
            model,
            "remove conditional unique indexes on the affected field before changing it",
        ));
    }
    if old.checks.iter().any(|check| check.uses(modified)) {
        return Err(invalid(
            model,
            &format!(
                "remove the CHECK using {modified} in a separate migration before changing this column"
            ),
        ));
    }
    Ok(())
}

// Test the same single-column rules as an explicit v3 upgrade. The full
// comparison and any interactions between edits still belong to compile.
pub(super) fn candidate(model: &str, old: &Table, new: &Table, edit: Edit) -> Result<Table> {
    validate_dependencies(model, old, &edit)?;
    transform(model, old, new, &[edit])
}

fn compile<'a>(
    before: &Schema,
    after: &mut Schema,
    edits: impl Iterator<Item = (&'a str, Edit)>,
) -> Result<Vec<Change>> {
    let mut grouped = BTreeMap::new();
    for (model, edit) in edits {
        grouped.entry(model).or_insert_with(Vec::new).push(edit);
    }
    let account = grouped
        .values()
        .flatten()
        .any(|edit| matches!(edit, Edit::AccountUuid { .. }));
    let mut projected = before.clone();
    let mut operations = Vec::new();
    let mut foreign_key = false;
    for (model, mut edits) in grouped {
        edits.sort();
        let old = before
            .models
            .get(model)
            .ok_or_else(|| invalid(model, "model did not exist"))?;
        let new = after
            .models
            .get(model)
            .ok_or_else(|| invalid(model, "model is not registered"))?;
        for edit in &edits {
            validate_dependencies(model, old, edit)?;
        }
        let mapped = match edits.as_slice() {
            _ if account => super::account::transform(before, old, new, &edits)?,
            [Edit::ForeignKey { column }] => {
                foreign_key = true;
                super::foreign::transform(before, old, new, column)?
            }
            _ if edits
                .iter()
                .any(|edit| matches!(edit, Edit::ForeignKey { .. })) =>
            {
                return Err(invalid(model, "record a foreign key change separately"));
            }
            _ => transform(model, old, new, &edits)?,
        };
        if mapped.columns.len() != new.columns.len() {
            if !account
                && !foreign_key
                && let Some(error) = new
                    .columns
                    .iter()
                    .filter(|field| !mapped.columns.iter().any(|old| old.name == field.name))
                    .find_map(|field| missing_fill(model, new, field))
            {
                return Err(error);
            }
            return Err(invalid(
                model,
                "record other column changes in a separate migration",
            ));
        }
        projected.models.insert(model.into(), mapped);
        operations.push(Change::Transform {
            model: model.into(),
            edits,
        });
    }
    // Align by the mapped names so a rename preserves its original ordinal.
    // The ordinary differ rejects all undeclared changes and constraint edits.
    after.align(&projected);
    let remaining = after.changes_from(&projected)?;
    if account && !remaining.is_empty() {
        return Err(Error::Schema(
            "record account conversions separately from other schema changes".into(),
        ));
    }
    operations.extend(remaining);
    if foreign_key && operations.len() != 1 {
        return Err(Error::Schema(
            "record a foreign key change separately".into(),
        ));
    }
    if operations
        .iter()
        .any(|op| op.reversible_version().is_some())
    {
        return Err(Error::Schema(
            "record key and CHECK changes separately from explicit column upgrades".into(),
        ));
    }
    Ok(operations)
}
