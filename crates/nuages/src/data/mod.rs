//! Typed storage for application services. Request permissions and audit records
//! belong to the service that owns the transaction, never to a SQL column.
mod binary;
pub use binary::Binary;
mod builtin;
mod file_path;
pub use builtin::{Email, FilePath, IpAddr, Slug, TimeDelta, UnicodeSlug, Url, Uuid};
pub use file_path::FileChoices;
mod calendar;
pub(crate) mod current;
pub use current::atomic;
pub use nuages_derive::atomic;
mod deferred;
pub use deferred::{Deferred, DeferredField, FetchMode};
mod execute;
pub use execute::Selected;
mod decimal;
pub(crate) mod document;
mod identity;
#[doc(hidden)]
pub mod lookup;
pub(crate) mod measurement;
#[cfg(any(feature = "files", feature = "images"))]
#[doc(hidden)]
pub mod media_fields;
mod migration;
mod named;
mod period;
#[doc(hidden)]
pub use period::{CalendarPart, PeriodRule};
mod native;
mod postgres;
pub use postgres::{PgArray, PgElement, PgEndpoint, PgRange, PgType};
#[cfg(feature = "dto")]
#[doc(hidden)]
pub mod projection_dto;
mod query;
mod rows;
mod scope;
#[cfg(all(test, feature = "sqlite"))]
mod tests;
mod text_rule;
mod transaction;
mod types;
mod validation;
pub use validation::{FieldValidator, ValidatedValue};
mod values;
mod wide;
pub use wide::WideDecimal;
pub(crate) use wide::parse as parse_wide;
mod writes;
pub use writes::ForUpdate;

mod selectors;
mod sql;
pub use selectors::OrderTerms;
pub(crate) use selectors::{aggregate_selector, column_selectors, order_methods, sort_selectors};
pub use sql::{ReadSql, SqlParam, SqlRow};

pub use crate::db::{PlanNode, QueryPlan};
use crate::error::FieldError;
#[doc(hidden)]
pub use crate::error::{Error, Result};
pub use calendar::{Date, LocalTime, UtcDateTime};
pub use catalog::{
    DraftColumn, DraftIssue, DraftStatus, DraftTable, Existing, ExistingComparison, ModelDraft,
    NativeRead,
};
pub use decimal::{Decimal, Rounding};
pub use document::{JsonDocument, JsonField, JsonPatch, JsonPath};
pub(crate) use identity::{AccountRef, Relation};
pub use identity::{ObjectId, RecordKey, UuidKey, UuidRef};
mod links;
mod one;
#[doc(hidden)]
pub use links::{LinkModel, native_id};
pub use measurement::{QueryStats, assert_queries, measure_queries};
pub(crate) use migration::catalog;
pub use migration::{
    AppMergeReview, AppMigration, Backfill, BackfillPlan, BackfillProgress, BackfillResume,
    BackfillStatus, BackfillStep, BranchPoint, BranchStep, ColumnChange, ConditionalUnique,
    ConstraintPlan, FillKind, ForeignConstraint, MergeReview, MigrationChange, MigrationDecision,
    MigrationDraft, MigrationGraph, MigrationId, MigrationImpact, MigrationNode, MigrationPoint,
    MigrationPreview, MigrationRecord, MigrationRecovery, MigrationRisk, MigrationState,
    MigrationStatus, Migrations, ModelConstraints, Rollout, RolloutStage, RolloutStep, Upgrade,
};
#[doc(hidden)]
pub use migration::{CheckExpr, CheckOp, CheckValue};
pub use migration::{
    DataMigration, DataStep, Historical, HistoricalField, HistoricalRow, HistoricalValue,
};
#[doc(hidden)]
pub use named::{
    BatchResult, FlatProjection, KeyedProjection, ProjectionDefault, ProjectionFields,
    ProjectionRoot, ProjectionSlot,
};
pub use named::{FromQuery, QueryView};
#[doc(hidden)]
pub use nuages_derive::__NuagesProjection;
pub use nuages_derive::queryset;
pub use nuages_derive::{Annotations, FromQuery, Model, ModelField, projection, schema};
pub use one::OneToOne;
#[doc(hidden)]
pub use one::{AccountColumn, OneTarget};
#[doc(hidden)]
pub use query::SqlFunction;
pub use query::composite::{CompositeKeys, CompositeModel, CompositeQuery};
pub use query::load::{Loaded, LoadedRow};
pub use query::{
    Annotated, AnnotationRecord, BatchProjection, JsonLookup, Metric, MetricFilter, MetricOrder,
    NamedAnnotation, PathMeasure, RecordMetrics,
};
pub use query::{
    Annotations, Assignment, Average, Column, Compare, ComputedMeasure, Correlated, CursorKey,
    CursorPage, Filter, Grouped, Groups, Having, JoinedQuery, KeyedPage, ManyToMany, Measure,
    MeasureOrder, Measures, Order, Ordered, Page, Projection, QueryLiteral, Ranked, Ranking,
    RelatedPage, Rows, Selection, Summable, ValueExpr, Window, WindowExpr, WindowFunctions,
    WindowRow, WindowRows,
};
pub(crate) use query::{BoundMeasures, JoinedLeaf, ListWindow, ReadColumns, SelectedRow, scalar};
pub use query::{Projected, ProjectionOrder, ProjectionRows, SetQuery};
pub use query::{QuerySet, ScalarSubquery, Subquery, load, paths};
#[doc(hidden)]
pub use rows::ProjectionWindow;
pub use rows::{BoundedRows, ModelRows};
pub(crate) use rows::{Bounds, ProjectionSpan, keyed_rows};
// Keep consuming methods out of wildcard imports. They participate only
// in macro expansions, where the named receiver is taken by value.
#[doc(hidden)]
pub mod named_read {
    pub use super::scope::NamedRead;
}
pub use scope::QueryScope;
pub(crate) use scope::{Source as QuerySource, scope_methods};
pub use transaction::{OnConflict, RelationChanges, SqlPreview, Through, Transaction};
pub use types::{Change, Key, Ref, Revision};
pub use values::ValueRows;

#[doc(hidden)]
pub use serde_json::Value as Json;
pub use text_rule::TextFormat;
#[doc(hidden)]
pub use text_rule::TextRule;
#[doc(hidden)]
pub use types::{__insert_value, InsertValue};
#[doc(hidden)]
pub use types::{Row, Scalar, Store};

/// Transparent application scalar. Use `#[derive(ModelField)]` on a
/// single-field tuple struct. Its inner type determines the physical
/// storage, schema validation and JSON representation. Put optionality on
/// the model field. For a string wrapper, opt into shared application rules
/// with `model_field`. By default the wrapper remains transparent.
///
/// ```
/// use nuages::prelude::*;
/// #[derive(ModelField)]
/// #[model_field(trim, normalize = str::to_ascii_uppercase, validate = Sku::validate, raw_max_len = 64)]
/// struct Sku(String);
/// impl Sku {
///     fn validate(value: &str) -> std::result::Result<(), &'static str> {
///         if !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric()) {
///             Ok(())
///         } else {
///             Err("invalid_sku")
///         }
///     }
/// }
///
/// #[derive(Model)]
/// #[model(name = "catalog.Item", table = "catalog_item")]
/// #[schema(fields(id, sku))]
/// struct Item { id: Key<Self>, sku: Sku }
/// schema!(ItemCard for Item, fields(id, sku), read_only);
///
/// let form = Form::new().field(Input::for_create(Item::SKU));
/// let values = form.encoded(b"sku=+ab12+").unwrap();
/// assert_eq!(values.text("sku").unwrap(), "AB12");
/// ```
///
/// The optional raw limit counts Unicode scalar values before trimming or
/// normalization. A longer spelling that is already canonical can be
/// permitted with `canonical_input_max_len` and an explicit normalizer.
/// Omit both input limits when only the stored length matters.
/// The column limit and validator apply to the result. Supply
/// a deterministic, idempotent normalizer. Stored values must already be
/// canonical, including defaults. Migrate any old values before enabling
/// a rule that would change them.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(ModelField)]
/// struct Code(Option<String>);
/// ```
pub trait ModelField: Store {
    type Storage: Store;
}

impl<T: ModelField> ModelField for Option<T> {
    type Storage = Option<T::Storage>;
}

/// A reusable application predicate. Build it with typed columns so normal
/// parameter binding, permissions, and backend compilation continue to apply.
pub trait Lookup<T> {
    fn filter<M: Model>(self, column: Column<M, T>) -> Filter<M>;
}

impl<M: Model, T> Column<M, T> {
    pub fn matches(self, lookup: impl Lookup<T>) -> Filter<M> {
        lookup.filter(self)
    }
}

impl<M, T: ModelField> Column<M, T> {
    /// Use the inner scalar's existing lookups and expressions explicitly.
    pub fn storage(self) -> Column<M, T::Storage> {
        Column::__new(self.field())
    }
}

#[doc(hidden)]
pub type ColumnReader = fn(&Row, &str) -> Result<Json>;

#[doc(hidden)]
pub fn read_column<T: Store>(row: &Row, column: &str) -> Result<Json> {
    Ok(T::read(row, column)?.json())
}

use serde::{Deserialize, Serialize};

/// A foreign key may point to a framework table with only a few selectable
/// columns. Listing a column here does not expose it through a resource.
pub trait Entity: Send + Sync + 'static {
    /// Framework account tables and existing entity markers use integer keys.
    /// Model derivation selects this from the declared id type.
    const KEY_KIND: Kind = Kind::Key;
    const TABLE: &'static str;
    const COLUMNS: &'static [&'static str];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Kind {
    Key,
    Ref,
    UuidKey,
    UuidRef,
    Text,
    Document,
    Pg(PgType),
    Bool,
    Integer,
    Float,
    Binary,
    Date,
    LocalTime,
    UtcDateTime,
    Decimal { precision: u8, scale: u8 },
    WideDecimal { precision: u8, scale: u8 },
    Revision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnDelete {
    Restrict,
    Cascade,
    SetNull,
}

/// A non-boolean insert default. Models borrow string literals and migration
/// snapshots own the text, so replay never consults a newer model declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiteralDefault<T = &'static str> {
    /// The database's statement time on INSERT, never a migration-time literal.
    Now,
    Integer(i64),
    Text(T),
}

/// A deterministic, same-row operation for a stored generated column.
/// References use logical names on a model and physical names in history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeneratedExpression<T = &'static str> {
    pub left: GeneratedOperand<T>,
    pub right: GeneratedOperand<T>,
    pub operator: GeneratedOperator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeneratedOperand<T> {
    Column(T),
    Integer(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeneratedOperator {
    Add,
    Subtract,
    Multiply,
}

/// Storage and request metadata produced from one field declaration.
/// The public read/write flags are upper bounds that policy may narrow.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Field {
    pub name: &'static str,
    pub column: &'static str,
    pub kind: Kind,
    /// Use a native server column for this logical type. SQLite always
    /// uses its existing exact representation.
    pub native: bool,
    pub nullable: bool,
    pub unique: bool,
    pub default: Option<bool>,
    pub literal_default: Option<LiteralDefault>,
    /// Filled on omission at the last insert boundary, without changing DDL.
    pub factory: bool,
    pub text_format: Option<TextFormat>,
    pub max_len: Option<usize>,
    /// Public physical column description. Separate from a form label or help text.
    pub db_comment: Option<&'static str>,
    /// PostgreSQL placement of this column's explicit single-column index.
    pub db_tablespace: Option<&'static str>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    /// Exact, bounded integer values use JSON numbers. Wide integers use strings.
    pub numeric_integer: bool,
    pub target: Option<&'static str>,
    pub target_columns: &'static [&'static str],
    pub on_delete: Option<OnDelete>,
    pub from_actor: bool,
    /// Set by the ORM clock. This does not install a database default.
    pub timestamp: Option<AutoTimestamp>,
    /// Computed by the database after each write and omitted from assignments.
    pub generated: Option<GeneratedExpression>,
    pub label: &'static str,
    pub help: Option<&'static str>,
    pub blank: Option<bool>,
    pub error_messages: &'static [(&'static str, &'static str)],
    pub multiline: bool,
    pub readable: bool,
    pub create: bool,
    pub update: bool,
    pub related: &'static [&'static str],
}

/// Application-managed UTC timestamps. The physical column remains a
/// non-null UtcDateTime, including when a service adopts this on an old field.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name="blog.Post",table="blog_post")]
/// struct Post {
///     id: Key<Self>,
///     #[column(auto_now)]
///     modified: Option<UtcDateTime>,
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoTimestamp {
    /// `#[column(auto_now_add)]` on insert only.
    Created,
    /// `#[column(auto_now)]` on insert and update.
    Modified,
}

impl Kind {
    pub const fn is_key(self) -> bool {
        matches!(self, Self::Key | Self::UuidKey)
    }
    pub const fn is_ref(self) -> bool {
        matches!(self, Self::Ref | Self::UuidRef)
    }

    /// Physical storage explicitly supported by the server schema and SQL compilers.
    pub const fn supports_native(self) -> bool {
        matches!(
            self,
            Self::Bool
                | Self::Date
                | Self::LocalTime
                | Self::UtcDateTime
                | Self::Decimal { .. }
                | Self::WideDecimal { .. }
                | Self::UuidKey
                | Self::UuidRef
                | Self::Document
                | Self::Pg(_)
        )
    }

    /// Validate the declaration without treating i128 units as i64 bounds.
    pub(crate) fn valid_decimal(self) -> bool {
        match self {
            Self::Decimal { precision, scale } => decimal::limit(precision, scale).is_ok(),
            Self::WideDecimal { precision, scale } => wide::offset(precision, scale).is_ok(),
            _ => false,
        }
    }

    /// Inclusive storage bounds for values encoded as signed integers.
    /// Both schema editors use these limits when replaying history.
    pub(crate) fn encoded_range(self) -> Result<(i64, i64)> {
        match self {
            Self::Decimal { precision, scale } => {
                let max = decimal::limit(precision, scale)?;
                Ok((-max, max))
            }
            Self::Date => Ok((Date::MIN_RAW, Date::MAX_RAW)),
            Self::LocalTime => Ok((LocalTime::MIN_RAW, LocalTime::MAX_RAW)),
            Self::UtcDateTime => Ok((UtcDateTime::MIN_RAW, UtcDateTime::MAX_RAW)),
            _ => Err(Error::Internal),
        }
    }
}

impl Field {
    /// Keep inferred editor controls separate from the fixed API contract.
    #[doc(hidden)]
    pub const fn __admin_field(&self, readable: bool, editable: bool) -> Self {
        Self {
            readable,
            create: editable,
            update: editable,
            ..*self
        }
    }
    /// Create storage-only metadata, for a hand-written model. Prefer
    /// `#[derive(Model)]` and [Column::field] for ordinary application code.
    /// Opt into any required public capabilities explicitly.
    ///
    /// ```
    /// use nuages::data::{Field, Kind};
    /// const NAME: Field = Field::new("name", "display_name", Kind::Text);
    /// assert!(!NAME.readable && !NAME.create && !NAME.update);
    /// ```
    pub const fn new(name: &'static str, column: &'static str, kind: Kind) -> Self {
        Self {
            name,
            column,
            kind,
            native: false,
            nullable: false,
            unique: false,
            default: None,
            literal_default: None,
            factory: false,
            text_format: None,
            max_len: None,
            db_comment: None,
            db_tablespace: None,
            min: None,
            max: None,
            numeric_integer: false,
            target: None,
            target_columns: &[],
            on_delete: None,
            from_actor: false,
            timestamp: None,
            generated: None,
            label: name,
            help: None,
            blank: None,
            error_messages: &[],
            multiline: false,
            readable: false,
            create: false,
            update: false,
            related: &[],
        }
    }

    /// Derive storage and input limits once, including through type aliases.
    #[doc(hidden)]
    pub const fn __integer_bounds(
        &mut self,
        range: Option<(i64, i64)>,
        min: Option<i64>,
        max: Option<i64>,
    ) {
        self.min = min;
        self.max = max;
        if let Some((low, high)) = range {
            assert!(
                matches!(self.kind, Kind::Integer),
                "integer bounds require integer storage"
            );
            self.numeric_integer = true;
            self.min = Some(match min {
                Some(n) => {
                    assert!(n >= low, "min below integer range");
                    n
                }
                None => low,
            });
            self.max = Some(match max {
                Some(n) => {
                    assert!(n <= high, "max above integer range");
                    n
                }
                None => high,
            });
        }
        if let (Some(low), Some(high)) = (self.min, self.max) {
            assert!(low <= high, "empty integer range");
        }
    }

    /// Whether the empty string can be submitted. SQL nullability and
    /// omission on a partial update are independent of this preference.
    pub fn allows_blank(&self) -> bool {
        self.kind == Kind::Text && self.blank.unwrap_or(self.nullable)
    }
    pub(crate) fn input_error(&self, mut error: FieldError) -> FieldError {
        if let Some((_, message)) = self
            .error_messages
            .iter()
            .find(|(code, _)| *code == error.code)
        {
            error.params["message"] = (*message).into();
        }
        error
    }

    pub(crate) fn generated_on_omission(&self) -> bool {
        self.factory || matches!(self.literal_default, Some(LiteralDefault::Now))
    }

    // These values are always supplied by the ORM or the database. A
    // default can be overridden by a normal assignment.
    pub(crate) fn managed_value(&self) -> bool {
        self.kind.is_key()
            || self.kind == Kind::Revision
            || self.timestamp.is_some()
            || self.generated.is_some()
    }

    /// Whether omitting this writable field would leave no value to store.
    pub fn required_on_create(&self) -> bool {
        !self.nullable
            && self.default.is_none()
            && self.literal_default.is_none()
            && !self.factory
            && self.timestamp.is_none()
            && self.generated.is_none()
    }

    /// The declared insert default in its wire representation. Respect field
    /// access before exposing this metadata to an application user.
    pub fn default_value(&self) -> Option<Json> {
        match self.literal_default {
            Some(LiteralDefault::Now) => None,
            Some(LiteralDefault::Integer(n)) if self.numeric_integer => Some(n.into()),
            Some(LiteralDefault::Integer(n)) => Some(Json::String(n.to_string())),
            Some(LiteralDefault::Text(s)) => Some(Json::String(s.into())),
            None => self.default.map(Json::Bool),
        }
    }

    // A form may opt into numeric u32 input for an underlying i64.
    // Model-bound forms and signup both return to the model wire format.
    pub(crate) fn restore_integer_wire(&self, value: &mut Json) {
        if self.kind == Kind::Integer && !self.numeric_integer && value.is_number() {
            *value = Json::String(value.to_string());
        }
    }

    /// Preserve i64 as decimal text and reject rounded or fractional JSON values.
    pub(crate) fn parse_integer(&self, value: &Json) -> std::result::Result<i64, FieldError> {
        if self.numeric_integer {
            let n = value
                .as_i64()
                .ok_or_else(|| FieldError::new(self.name, "invalid_type"))?;
            self.validate_integer(n)?;
            return Ok(n);
        }
        let raw = value
            .as_str()
            .ok_or_else(|| FieldError::new(self.name, "invalid_type"))?;
        self.integer_input(raw)
    }

    pub(crate) fn integer_input(&self, raw: &str) -> std::result::Result<i64, FieldError> {
        let number = self.integer_literal(raw)?;
        self.validate_integer(number)?;
        Ok(number)
    }

    fn integer_literal(&self, raw: &str) -> std::result::Result<i64, FieldError> {
        // Reject a sign on zero, leading zeros and '+' without allocating
        // another string. The parser checks remaining digits and overflow.
        let invalid = || FieldError::new(self.name, "invalid_value");
        match raw.as_bytes() {
            b"0" => Ok(0),
            [b'1'..=b'9', ..] | [b'-', b'1'..=b'9', ..] => raw.parse().map_err(|_| invalid()),
            _ => Err(invalid()),
        }
    }

    fn validate_integer(&self, number: i64) -> std::result::Result<(), FieldError> {
        if let Some(min) = self.min
            && number < min
        {
            return Err(FieldError::new(self.name, "too_small")
                .with_params(serde_json::json!({"min": min.to_string()})));
        }
        if let Some(max) = self.max
            && number > max
        {
            return Err(FieldError::new(self.name, "too_large")
                .with_params(serde_json::json!({"max": max.to_string()})));
        }
        Ok(())
    }

    pub fn validate_text(&self, text: &str) -> Result<()> {
        if text.contains('\0') || self.max_len.is_some_and(|len| text.chars().count() > len) {
            return Err(Error::Invalid(self.name));
        }
        Ok(())
    }
}

/// The maximum items per parent and an optional named output schema.
/// A plain size keeps the registered response and its existing permissions.
/// Use [ReadSchema::preview] to restrict the output to declared fields.
pub struct ChildPreview<M> {
    pub(crate) size: u32,
    pub(crate) fields: Option<&'static [&'static str]>,
    model: std::marker::PhantomData<fn() -> M>,
}
impl<M> From<u32> for ChildPreview<M> {
    fn from(size: u32) -> Self {
        Self {
            size,
            fields: None,
            model: std::marker::PhantomData,
        }
    }
}

/// A named, read-only subset of the model's explicitly readable fields.
/// Resource and row policies can narrow this list further. Relations retain
/// the model's declared subfields.
///
/// ```compile_fail
/// use nuages::data::{Key,Model,schema};
/// #[derive(Model)]
/// #[model(name = "catalog.Tag",table = "catalog_tag")]
/// #[schema(fields(id))]
/// struct Tag { id: Key<Tag>, internal: String }
/// schema!(TagView for Tag, fields(id, internal), read_only);
/// ```
///
/// ```compile_fail
/// use nuages::data::{Key,Model,schema};
/// #[derive(Model)]
/// #[model(name = "catalog.Tag",table = "catalog_tag")]
/// #[schema(fields(id))]
/// struct Tag { id: Key<Tag> }
/// schema!(TagView for Tag, fields(id, missing), read_only);
/// ```
pub trait ReadSchema<M: Model> {
    const FIELDS: &'static [&'static str];

    /// Choose the output fields of an authorized child page. The source
    /// still authorizes the parent relation and any aggregate separately.
    fn preview(size: u32) -> ChildPreview<M> {
        ChildPreview {
            fields: Some(Self::FIELDS),
            ..size.into()
        }
    }

    /// Reuse the order of a flat `projection!` marked `#[projection(read)]`.
    /// [crate::AdminFields] still verifies editability for a form layout.
    fn columns() -> impl Selection<M>
    where
        Self: FlatProjection<M>,
    {
        Self::__fields().columns
    }
}

/// Typed column handles generated by `#[derive(Model)]`.
///
/// Each field of `ModelName::cols()` is the same [Column] as its uppercase
/// constant. The handles describe storage and do not change which fields
/// a resource can expose. Hand-written [trait@Model] implementations need not
/// implement this trait to keep using [Model::query].
pub trait HasColumns: Model {
    type Columns: 'static;
    #[doc(hidden)]
    fn column_set() -> &'static Self::Columns;

    /// Root selectors for predicates. Direct scalar fields are ordinary
    /// columns. Foreign keys and declared collections also expose paths.
    type Filters: 'static;
    #[doc(hidden)]
    fn filter_columns() -> &'static Self::Filters;

    #[doc(hidden)]
    type PathColumns<P: paths::Path<Target = Self>>: 'static;
    #[doc(hidden)]
    fn path_columns<P: paths::Path<Target = Self>>() -> &'static Self::PathColumns<P>;

    /// Local, selectable fields only. Used to compile typed admin cells.
    #[doc(hidden)]
    fn __cell(_name: &str) -> Option<(std::any::TypeId, fn(&Self) -> &dyn std::any::Any)> {
        None
    }
}

/// Derive on a struct with an `id: Key<Self>` or `id: UuidKey<Self>`.
/// An omitted `#[schema]` opts into storage only. The default HTTP field set
/// is empty in this case. Declare database constraints with `check(...)`.
///
/// ```
/// use nuages::data::{Key, Model};
/// #[derive(Model)]
/// #[model(name="events.Room", table="room", crate="nuages",
///         check(remaining >= 0 && remaining <= capacity),
///         check(!closed || remaining.is_null() || remaining == 0))]
/// struct Room {
///     id: Key<Self>,
///     capacity: i64,
///     remaining: Option<i64>,
///     closed: bool,
/// }
/// ```
///
/// ```compile_fail
/// use nuages::data::{Key, Model};
/// #[derive(Model)]
/// #[model(name="events.Room", table="room", crate="nuages", check(remaining < closed))]
/// struct Room { id: Key<Self>, remaining: i64, closed: bool }
/// ```
pub trait Model: Entity + Sized {
    type Id: RecordKey<Self>;
    const NAME: &'static str;
    /// Rust identifier for generated declarations, independent of the storage label.
    const RUST_NAME: &'static str = Self::NAME;
    const FIELDS: &'static [Field];
    /// A derived editor can select ordinary fields without opening any HTTP
    /// schema. Hand-written models use only the fields explicitly declared.
    #[doc(hidden)]
    const ADMIN_FIELDS: &'static [Field] = Self::FIELDS;
    #[doc(hidden)]
    const ADMIN_RESOURCE: &'static str = Self::NAME;
    /// Default display order. Overrides on a query or resource replace all
    /// these keys. This is query metadata and is never part of a migration.
    const DEFAULT_ORDER: &'static [Order<Self>] = &[];
    /// One decoder per field in declaration order. Hand-written models
    /// without these codecs keep their complete-row decoding path.
    #[doc(hidden)]
    const COLUMN_READERS: &'static [ColumnReader] = &[];
    /// Runtime-only rules. Stored schemas describe physical values and
    /// never serialize a callback or a Rust type name.
    #[doc(hidden)]
    fn insert_default(_name: &str) -> Option<Result<Scalar>> {
        None
    }
    #[doc(hidden)]
    fn validator(_name: &str) -> Option<FieldValidator> {
        None
    }
    #[doc(hidden)]
    fn text_rule(_name: &str) -> Option<TextRule> {
        None
    }
    const AUDIT_REQUIRED: bool;
    /// Opt into a dynamic read selection. Never enables resource mutations.
    const READ_ALL: bool = false;
    /// A mandatory typed scope foreign key, resolved on storage operations.
    const SCOPE: Option<&'static str> = None;
    /// Ordered groups of logical field names, independent of SQL identifiers.
    const UNIQUE: &'static [&'static [&'static str]] = &[];
    #[doc(hidden)]
    const PERIODS: &'static [PeriodRule] = &[];
    /// Check calendar-scoped uniqueness for a stored model on the active
    /// snapshot. Use database uniqueness to arbitrate concurrent writes.
    fn validate_unique_periods(&self) -> impl Future<Output = Result<()>> + Send {
        current::access(crate::db::TxMode::Snapshot, async |tx| {
            let query = Self::query();
            let prepared = tx.prepare(&query)?;
            prepared
                .validate_periods(tx.connection_mut(), self, None, |f, _| Ok(f.name))
                .await
        })
    }
    const INDEXES: &'static [&'static [&'static str]] = &[];
    /// Simple many-to-many declarations own a separate storage model.
    #[doc(hidden)]
    const LINKS: &'static [LinkModel] = &[];

    /// Logical key fields and a typed partial-index predicate.
    #[doc(hidden)]
    fn conditional_unique() -> Vec<(&'static [&'static str], CheckExpr)> {
        Vec::new()
    }

    /// Model-level database constraints, declared with `#[model(check(...))]`.
    /// The derive checks storage types, then each migration stores a typed tree.
    #[doc(hidden)]
    fn checks() -> Vec<CheckExpr> {
        Vec::new()
    }

    /// Exact Rust type of a framework-managed account reference. This is
    /// local to one application and never belongs in a schema snapshot.
    #[doc(hidden)]
    fn account_reference(_field: &str) -> Option<std::any::TypeId> {
        None
    }

    fn id(&self) -> Self::Id;
    fn revision(&self) -> Option<Revision>;
    fn value(&self, field: &Field) -> Json;

    #[doc(hidden)]
    fn decode(row: &Row) -> Result<Self>;

    /// Borrow typed columns by Rust field name. An existing inherent method
    /// with this name can coexist with `<Product as Model>::cols()`.
    fn cols() -> &'static <Self as HasColumns>::Columns
    where
        Self: HasColumns,
    {
        Self::column_set()
    }

    /// Start a reusable query over this model. The transaction still checks
    /// registration and applies the current organization at execution.
    fn query() -> QuerySet<Self> {
        QuerySet::new(Filter::all())
    }

    /// Lock matching keys inside the caller's explicit write transaction.
    fn for_update() -> ForUpdate<Self> {
        Self::query().for_update()
    }

    /// Read just one field through a to-one path. A plain model is a
    /// detached value, so this rechecks its key in the current scope.
    /// Use [Self::fetch_mode] for peer reads within a single result.
    fn load<F: DeferredField<Self>>(
        &self,
        field: impl FnOnce(&<Self as HasColumns>::Filters) -> F,
    ) -> impl Future<Output = Result<F::Output>> + Send
    where
        Self: HasColumns,
    {
        deferred::single::<Self, F>(self.id(), field(Self::filter_columns()))
    }

    /// Configure explicit deferred reads for the returned rows.
    fn fetch_mode(mode: FetchMode) -> Selected<Self, Deferred<Self>>
    where
        Self: HasColumns,
    {
        Self::query().fetch_mode(mode)
    }

    /// Join to-one references and batch collections on the parent result.
    fn with<P>(
        paths: impl FnOnce(&<Self as HasColumns>::Filters) -> P,
    ) -> Selected<Self, Loaded<Self, P::Output>>
    where
        Self: load::LoadModel,
        P: load::Request<Self, <Self as load::LoadModel>::Empty, load::Auto>,
    {
        Self::query().with(paths)
    }

    /// Batch the chosen relationships, including single references.
    fn prefetch<P>(
        paths: impl FnOnce(&<Self as HasColumns>::Filters) -> P,
    ) -> Selected<Self, Loaded<Self, P::Output>>
    where
        Self: load::LoadModel,
        P: load::Request<Self, <Self as load::LoadModel>::Empty, load::Batch>,
    {
        Self::query().prefetch(paths)
    }

    /// Start a model query with typed column names. The closure runs once,
    /// while building the query. Use [QuerySet::filter] on an existing scope.
    ///
    /// ```
    /// use nuages::prelude::*;
    /// #[derive(Model)]
    /// #[model(name = "shop.Product", table = "product", crate = "nuages")]
    /// struct Product { id: Key<Self>, is_active: bool, stock: i64, price: i64 }
    /// let minimum = 0;
    /// let query = Product::filter(|p| p.is_active & p.stock.gt(minimum))
    ///     .order_by(|p| p.price);
    /// ```
    ///
    /// A condition must belong to the queried model.
    /// ```compile_fail
    /// use nuages::prelude::*;
    /// #[derive(Model)]
    /// #[model(name = "shop.Product", table = "product", crate = "nuages")]
    /// struct Product { id: Key<Self>, stock: i64 }
    /// #[derive(Model)]
    /// #[model(name = "shop.Order", table = "shop_order", crate = "nuages")]
    /// struct OrderLine { id: Key<Self>, stock: i64 }
    /// let _ = Product::filter(|_| OrderLine::STOCK.gt(0));
    /// ```
    fn filter<P>(predicate: impl FnOnce(&<Self as HasColumns>::Filters) -> P) -> QuerySet<Self>
    where
        Self: HasColumns,
        P: Into<Filter<Self>>,
    {
        Self::query().filter(predicate)
    }

    /// Start with an already composed filter predicate.
    fn filter_expr(condition: impl Into<Filter<Self>>) -> QuerySet<Self> {
        Self::query().filter_expr(condition)
    }

    /// Start with rows for which the supplied condition is false or unknown.
    /// `!predicate` still follows SQL NOT and leaves an unknown value unknown.
    fn exclude<P>(predicate: impl FnOnce(&<Self as HasColumns>::Filters) -> P) -> QuerySet<Self>
    where
        Self: HasColumns,
        P: Into<Filter<Self>>,
    {
        Self::query().exclude(predicate)
    }

    /// Start with an already composed exclude predicate.
    fn exclude_expr(condition: impl Into<Filter<Self>>) -> QuerySet<Self> {
        Self::query().exclude_expr(condition)
    }

    /// Start with an explicit ordering, replacing any previous ordering
    /// when the same method is called again on the query.
    fn order_by<K>(keys: impl FnOnce(&<Self as HasColumns>::Filters) -> K) -> QuerySet<Self>
    where
        Self: HasColumns,
        K: OrderTerms<Order<Self>>,
    {
        Self::query().order_by(keys)
    }
    /// Start with a prepared key or tuple of keys.
    fn order_by_expr(order: impl OrderTerms<Order<Self>>) -> QuerySet<Self> {
        Self::query().order_by_expr(order)
    }

    /// Update one matching row, checking the revision for versioned models.
    fn update(
        id: Self::Id,
        expected: Option<Revision>,
        values: impl Into<Vec<Assignment<Self>>>,
    ) -> impl Future<Output = Result<Self>> + Send {
        let values = values.into();
        async move { Self::query().update(id, expected, values).await }
    }

    /// Delete one matching row, checking the revision for versioned models.
    fn delete(id: Self::Id, expected: Option<Revision>) -> impl Future<Output = Result<()>> + Send {
        async move { Self::query().delete(id, expected).await }
    }

    selectors::direct_reads!(Self => QuerySet<Self>);

    /// Read one key, or one position per input key, including missing
    /// and repeated keys. See [QuerySet::get] for examples.
    fn get<K: lookup::Keys<Self>>(
        keys: K,
    ) -> impl Future<Output = Result<lookup::Rows<Self, K, Self>>> + Send {
        async move { Self::query().get(keys).await }
    }

    /// Look up a batch of keys in input order. Repeats keep their positions
    /// and missing keys yield `None`. See [QuerySet::get_many] for filtered reads.
    fn get_many(ids: &[Self::Id]) -> impl Future<Output = Result<Vec<Option<Self>>>> + Send {
        async move { Self::query().get_many(ids).await }
    }

    /// Read only the primary keys in the same order as the model query.
    fn keys() -> impl Future<Output = Result<Vec<Self::Id>>> + Send {
        async { Self::query().keys().await }
    }

    /// Continue from a signed position or pass (None, size) for the first page.
    fn cursor_page(
        key: &CursorKey,
        page: (Option<&str>, u32),
    ) -> impl Future<Output = Result<CursorPage<Self>>> + Send {
        async move { Self::query().cursor_page(key, page).await }
    }

    /// Select a named projection, including explicitly requested relations.
    fn select<V: FromQuery<Self>>() -> Selected<Self, V> {
        Self::query().select()
    }

    /// Start a read of a scalar, expression or tuple of values.
    fn values<S: Projected<Self>>(select: impl FnOnce(&Self::Filters) -> S) -> ValueRows<Self, S>
    where
        Self: HasColumns,
    {
        Self::query().values(select)
    }

    /// Start a read with previously constructed columns or expressions.
    fn values_expr<S: Projected<Self>>(columns: S) -> ValueRows<Self, S> {
        Self::query().values_expr(columns)
    }

    /// Reduce the whole storage model to one typed result.
    fn aggregate<A: Measures<Self>>(
        select: impl FnOnce(&Self::Columns) -> A,
    ) -> impl Future<Output = Result<A::Output>> + Send
    where
        Self: HasColumns,
    {
        Self::aggregate_expr(select(Self::cols()))
    }

    /// Reduce the whole model with a previously built measure.
    fn aggregate_expr<A: Measures<Self>>(
        measures: A,
    ) -> impl Future<Output = Result<A::Output>> + Send {
        async move { Self::query().aggregate_expr(measures).await }
    }

    /// Compute independent related values per parent.
    fn annotate<A: Annotations<Self>>(
        select: impl FnOnce(&Self::Filters) -> A,
    ) -> Annotated<Self, A>
    where
        Self: HasColumns,
    {
        Self::query().annotate(select)
    }

    fn annotate_expr<A: Annotations<Self>>(annotations: A) -> Annotated<Self, A> {
        Self::query().annotate_expr(annotations)
    }

    /// Read a named result with typed relationship measures.
    fn annotate_as<S: AnnotationRecord<Self>>()
    -> Annotated<Self, impl RecordMetrics<Self, S>, NamedAnnotation<S, true>>
    where
        Self: HasColumns,
    {
        Self::query().annotate_as::<S>()
    }

    /// Use named calculations for filtering or ordering only.
    fn alias<S: AnnotationRecord<Self>>()
    -> Annotated<Self, impl RecordMetrics<Self, S>, NamedAnnotation<S, false>>
    where
        Self: HasColumns,
    {
        Self::query().alias::<S>()
    }

    /// Start a grouped report from one local column, expression or tuple.
    fn group_by<K: Projected<Self>>(select: impl FnOnce(&Self::Columns) -> K) -> Grouped<Self, K>
    where
        Self: HasColumns,
    {
        Self::query().group_by(select)
    }

    /// Start a grouped report with previously constructed keys.
    fn group_by_expr<K: Projected<Self>>(keys: K) -> Grouped<Self, K> {
        Self::query().group_by_expr(keys)
    }

    /// Insert using the same assignment checks as [Transaction::insert].
    fn create(
        values: impl Into<Vec<Assignment<Self>>>,
    ) -> impl Future<Output = Result<Self>> + Send {
        let values = values.into();
        async move {
            current::access(crate::db::TxMode::Write, async move |tx| {
                tx.insert(values).await
            })
            .await
        }
    }

    /// Insert all rows in one transaction. Returns a count, never guessed
    /// keys. See [Transaction::insert_many] for the batch write contract.
    fn create_many(rows: Vec<Vec<Assignment<Self>>>) -> impl Future<Output = Result<usize>> + Send {
        current::access(crate::db::TxMode::Write, async move |tx| {
            tx.insert_many(rows).await
        })
    }

    /// Set a column to an individual value for each key in one transaction.
    /// Start with [Self::filter] to enforce additional predicates.
    fn set_many<T: Store + Send>(
        column: Column<Self, T>,
        changes: Vec<(Self::Id, T)>,
    ) -> impl Future<Output = Result<usize>> + Send {
        async move { Self::query().set_many(column, changes).await }
    }

    /// Find a direct-storage model by a declared unique key, or insert it
    /// with the supplied defaults. Returns `(row, created)`. An existing row
    /// keeps its values. Supply all key columns except the active organization.
    /// This requires a writable transaction even when the row already exists.
    /// See [Transaction::get_or_create] for conflict handling.
    fn get_or_create(
        key: impl IntoIterator<Item = Assignment<Self>> + Send,
        defaults: impl IntoIterator<Item = Assignment<Self>> + Send,
    ) -> impl Future<Output = Result<(Self, bool)>> + Send {
        current::access(crate::db::TxMode::Write, async move |tx| {
            tx.get_or_create(key, defaults).await
        })
    }

    /// Insert the key and values or update only the supplied non-key fields
    /// of the matching row. Returns `(row, created)`. As with
    /// [Transaction::update_or_create], versioned models require an explicit
    /// [Self::update] with the expected revision.
    fn update_or_create(
        key: impl IntoIterator<Item = Assignment<Self>> + Send,
        values: impl IntoIterator<Item = Assignment<Self>> + Send,
    ) -> impl Future<Output = Result<(Self, bool)>> + Send {
        current::access(crate::db::TxMode::Write, async move |tx| {
            tx.update_or_create(key, values).await
        })
    }

    fn field(name: &str) -> Result<&'static Field> {
        Self::FIELDS
            .iter()
            .find(|f| f.name == name)
            .ok_or(Error::Invalid("field"))
    }

    fn assignment(field: &Field, value: Json) -> Result<Assignment<Self>> {
        Assignment::from_json(field, value)
    }
}
