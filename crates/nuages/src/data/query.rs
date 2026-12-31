//! Predicates are model-scoped and independent of SQL. The compiler selects
//! expressions for the active connection; the executor owns placeholders and
//! driver-specific binds.
mod cursor;
pub use cursor::{CursorKey, CursorPage};
mod correlate;
pub use correlate::{
    Annotated, AnnotationRecord, Annotations, Correlated, Metric, MetricFilter, MetricOrder,
    NamedAnnotation, PathMeasure, RecordMetrics,
};
pub mod paths;
mod subqueries;
pub use subqueries::{ScalarSubquery, Subquery};
mod window;
pub use window::{
    Ranked, Ranking, Rows, Window, WindowExpr, WindowFunctions, WindowRow, WindowRows,
};
mod aggregate;
pub(crate) use aggregate::BoundMeasures;
pub use aggregate::{
    Average, ComputedMeasure, Grouped, Groups, Having, Measure, MeasureOrder, Measures, Summable,
};
mod relations;
pub use relations::load;
pub use relations::{BatchProjection, Projected, ProjectionOrder, ProjectionRows, SetQuery};
pub use relations::{JoinedQuery, KeyedPage, ManyToMany, Projection, RelatedPage, Selection};
mod columns;
pub(crate) use columns::{JoinedLeaf, ReadColumns, SelectedRow};

use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet, HashSet},
    marker::PhantomData,
    sync::Arc,
};

use super::{
    Entity, Field, Json, Key, Kind, Model, ObjectId, RecordKey, Ref, Revision, Row, Store, UuidKey,
    UuidRef, identity::Relation, rows::Bounds, types::Scalar,
};
use crate::{
    db::{self, Conn, Dialect, Statement as Sql},
    error::{Error, Result},
};

mod change;
pub(super) mod clock;
pub use change::JsonLookup;
use change::Node;
pub use change::{SqlFunction, ValueExpr};
mod comparison;
pub mod composite;
mod postgres;
use comparison::Operand;
pub use comparison::{Compare, Ordered, QueryLiteral};

type Marker<M> = PhantomData<fn() -> M>;
type Joined<M> = (M, BTreeMap<&'static str, String>);

pub struct Column<M, T>(&'static Field, Marker<(M, T)>);
impl<M, T> Copy for Column<M, T> {}
impl<M, T> Clone for Column<M, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M, T> Column<M, T> {
    #[doc(hidden)]
    pub const fn __new(field: &'static Field) -> Self {
        Self(field, PhantomData)
    }
    pub const fn field(self) -> &'static Field {
        self.0
    }
    pub const fn asc(self) -> Order<M> {
        Order(self.0, SortDirection::ASC, PhantomData, None)
    }
    pub const fn desc(self) -> Order<M> {
        Order(self.0, SortDirection::DESC, PhantomData, None)
    }
}

impl<M, T: Store> Column<M, T> {
    #[doc(hidden)]
    pub const fn __one(self) -> bool {
        T::ONE_TO_ONE || self.0.unique
    }

    pub fn eq(self, value: impl QueryLiteral<T>) -> Filter<M> {
        Filter::new(Expr::Eq(self.0, value.into_literal().scalar()))
    }

    pub fn is_in(self, values: impl IntoIterator<Item = T>) -> Filter<M> {
        Filter::new(Expr::In(
            self.0,
            values.into_iter().map(Store::scalar).collect(),
        ))
    }

    pub fn set(self, value: T) -> Assignment<M> {
        Assignment(self.0, Node::Literal(value.scalar()), PhantomData)
    }
}

impl<M, T> Column<M, Option<T>> {
    pub fn is_null(self) -> Filter<M> {
        Filter::new(Expr::Eq(self.0, Scalar::Null))
    }
}

impl<M> Column<M, i64> {
    /// Parse a canonical integer string for a custom input, preserving the
    /// model's minimum and field error. This does not grant write access.
    pub fn parse_integer(self, raw: &str) -> std::result::Result<i64, crate::FieldError> {
        self.field().integer_input(raw)
    }
}

impl<M> Column<M, String> {
    pub fn contains(self, value: &str) -> Filter<M> {
        Filter::new(Expr::Contains(self.0, value.to_owned()))
    }
}

impl<M, T: Entity> Column<M, Ref<T>> {
    pub fn belongs_to(self, key: Key<T>) -> Filter<M> {
        self.eq(Ref::new(key))
    }
}

impl<M, T: Entity> Column<M, UuidRef<T>> {
    pub fn belongs_to(self, key: UuidKey<T>) -> Filter<M> {
        self.eq(UuidRef::new(key))
    }
}

pub(super) fn registered<M: Model>(field: &Field) -> Result<&'static Field> {
    let actual = M::field(field.name)?;
    if actual != field {
        return Err(Error::Invalid("field"));
    }
    Ok(actual)
}

pub(crate) fn scalar(field: &Field, value: Json) -> Result<Scalar> {
    match (field.kind, value) {
        (_, Json::Null) if field.nullable => Ok(Scalar::Null),
        (Kind::Ref | Kind::Key, Json::String(id)) => Ok(id.parse::<Key<()>>()?.scalar()),
        (Kind::UuidRef | Kind::UuidKey, Json::String(id)) => {
            Ok(id.parse::<UuidKey<()>>()?.scalar())
        }
        (Kind::Text, Json::String(text)) => {
            field.validate_text(&text)?;
            Ok(Scalar::Text(text))
        }
        (Kind::Document, value) => {
            Ok(super::JsonDocument::unwrap_wire(value, field.nullable)?.scalar())
        }
        (Kind::Float, Json::Number(n)) => n
            .as_f64()
            .filter(|v| v.is_finite())
            .map(Store::scalar)
            .ok_or(Error::Invalid(field.name)),
        (Kind::Binary, Json::String(s)) => Ok(s.parse::<super::Binary>()?.scalar()),
        (Kind::Bool, Json::Bool(b)) => Ok(Scalar::Bool(b)),
        (Kind::Pg(pg), value) => Ok(Scalar::Text(pg.normalize(value, false)?.to_string())),
        (Kind::Date, Json::String(s)) => Ok(s.parse::<super::Date>()?.scalar()),
        (Kind::LocalTime, Json::String(s)) => Ok(s.parse::<super::LocalTime>()?.scalar()),
        (Kind::UtcDateTime, Json::String(s)) => Ok(s.parse::<super::UtcDateTime>()?.scalar()),
        (Kind::WideDecimal { precision, scale }, Json::String(value)) => super::wide::encode(
            super::wide::parse(&value, precision, scale)?,
            precision,
            scale,
        )
        .map(Scalar::Text),
        (Kind::Decimal { precision, scale }, Json::String(value)) => {
            super::decimal::parse_scaled(&value, precision, scale).map(Scalar::Integer)
        }
        (Kind::Integer, value) => field
            .parse_integer(&value)
            .map(Scalar::Integer)
            .map_err(|_| Error::Invalid(field.name)),
        (Kind::Revision, Json::Number(n)) => {
            Ok(Revision::new(n.as_i64().ok_or(Error::Invalid(field.name))?)?.scalar())
        }
        _ => Err(Error::Invalid(field.name)),
    }
}

/// An internal storage change. The resource must authorize client-supplied
/// names separately before merging its server-supplied fields.
pub struct Assignment<M>(&'static Field, Node, Marker<M>);

impl<M: Model> Assignment<M> {
    pub(super) fn from_json(field: &Field, mut value: Json) -> Result<Self> {
        let field = registered::<M>(field)?;
        if let Some(rule) = M::text_rule(field.name)
            && let Json::String(s) = value
        {
            value = Json::String(
                rule.prepare(s)
                    .map_err(|code| Error::field(field.name, code))?,
            );
        }
        Self::from_decoded(field, value)
    }

    // Bound resources have already checked the raw input *before* trimming.
    // Never apply raw length rules to a potentially expanded result.
    pub(crate) fn from_decoded(field: &'static Field, value: Json) -> Result<Self> {
        if field.managed_value() {
            return Err(Error::Invalid(field.name));
        }
        Ok(Self(
            field,
            Node::Literal(scalar(field, value)?),
            PhantomData,
        ))
    }

    /// Return the wire representation of a typed, literal edit. Actions
    /// re-enter the resource binder so aliases, choices, field policies,
    /// custom writers and required controls cannot be bypassed.
    pub(crate) fn edit_value(self) -> Result<(&'static Field, Json)> {
        let field = registered::<M>(self.0)?;
        let value = match (field.kind, self.1.literal()?) {
            (_, Scalar::Null) if field.nullable => Json::Null,
            (Kind::Text | Kind::UuidRef, Scalar::Text(v)) => Json::String(v.clone()),
            (Kind::Integer, Scalar::Integer(v)) if field.numeric_integer => Json::from(*v),
            (Kind::Float, Scalar::Float(bits)) if f64::from_bits(*bits).is_finite() => {
                Json::from(f64::from_bits(*bits))
            }
            (Kind::Binary, Scalar::Binary(bytes)) => Json::String(hex::encode(bytes)),
            (Kind::Integer | Kind::Ref, Scalar::Integer(v)) => v.json(),
            (Kind::Bool, Scalar::Bool(v)) => v.json(),
            (Kind::Pg(pg), Scalar::Text(v)) => pg.normalize(serde_json::from_str(v)?, false)?,
            (Kind::Date, Scalar::Integer(v)) => super::Date::from_raw(*v)?.json(),
            (Kind::LocalTime, Scalar::Integer(v)) => super::LocalTime::from_raw(*v)?.json(),
            (Kind::UtcDateTime, Scalar::Integer(v)) => super::UtcDateTime::from_raw(*v)?.json(),
            (Kind::WideDecimal { precision, scale }, Scalar::Text(raw)) => Json::String(
                super::decimal::Scaled(super::wide::decode(raw, precision, scale)?, scale)
                    .to_string(),
            ),
            (Kind::Decimal { scale, .. }, Scalar::Integer(v)) => {
                Json::String(super::decimal::Scaled(*v, scale).to_string())
            }
            (Kind::Document, Scalar::Text(v)) => {
                let value = v.parse::<super::JsonDocument>()?.into_value();
                if field.nullable {
                    super::JsonDocument::wrap(value)
                } else {
                    value
                }
            }
            (_, Scalar::Rejected(code)) => return Err(Error::field(field.name, code)),
            _ => return Err(Error::Invalid("admin literal")),
        };
        Ok((field, value))
    }

    pub fn field(&self) -> &'static Field {
        self.0
    }

    /// A browser posts every control in each existing inline. Compare
    /// typed values, not string representations such as 1.0 versus 1.00.
    pub(crate) fn unchanged(&self, row: &M) -> bool {
        matches!(&self.1, Node::Literal(value) if scalar(self.0,row.value(self.0)).is_ok_and(|old|old==*value))
    }
}

#[derive(Clone, Copy)]
struct SortDirection {
    descending: bool,
    nulls_first: bool,
}

impl SortDirection {
    const ASC: Self = Self {
        descending: false,
        nulls_first: false,
    };
    const DESC: Self = Self {
        descending: true,
        nulls_first: false,
    };

    /// The MySQL discriminator repeats the expression, including its binds.
    /// Use the same writer for columns, projection aliases and aggregate terms.
    fn write(
        self,
        sql: &mut Sql,
        dialect: Dialect,
        nullable: bool,
        value: impl Fn(&mut Sql) -> Result<()>,
    ) -> Result<()> {
        if nullable && dialect == Dialect::MySql {
            sql.push("CASE WHEN ");
            value(sql)?;
            sql.push(if self.nulls_first {
                " IS NULL THEN 0 ELSE 1 END, "
            } else {
                " IS NULL THEN 1 ELSE 0 END, "
            });
        }
        value(sql)?;
        sql.push(if self.descending { " DESC" } else { " ASC" });
        if nullable && dialect != Dialect::MySql {
            sql.push(if self.nulls_first {
                " NULLS FIRST"
            } else {
                " NULLS LAST"
            });
        }
        Ok(())
    }

    fn column(self, sql: &mut Sql, dialect: Dialect, column: &str, nullable: bool) -> Result<()> {
        self.write(sql, dialect, nullable, |sql| {
            sql.push(column);
            Ok(())
        })
    }
}

/// One ordered column. Both ascending and descending orders default to NULL last.
pub struct Order<M>(
    &'static Field,
    SortDirection,
    Marker<M>,
    Option<paths::PathOrder>,
);

impl<M> Copy for Order<M> {}
impl<M> Clone for Order<M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M> Order<M> {
    fn direction(self) -> SortDirection {
        self.1
    }
    pub fn field(self) -> &'static Field {
        self.0
    }
    pub(crate) fn is_related(self) -> bool {
        self.3.is_some()
    }

    // Standalone registrations keep sort keys with other type-erased
    // options. Restore the editor's own field descriptor before validation.
    pub(crate) fn erased(self) -> Order<()> {
        Order(self.0, self.1, PhantomData, self.3)
    }

    pub(crate) fn for_editor<N: Model>(self) -> Result<Order<N>> {
        let field = self.local_field()?;
        Ok(Order(N::field(field.name)?, self.1, PhantomData, None))
    }

    fn path_id(self) -> Option<TypeId> {
        self.3.map(|path| path.id)
    }

    /// Some consumers need a physical column on the source model itself.
    /// Never interpret a same-named leaf as a local column.
    fn local_field(self) -> Result<&'static Field> {
        if self.is_related() {
            return Err(Error::Invalid("ordering requires a local column"));
        }
        Ok(self.0)
    }
    pub fn descending(self) -> bool {
        self.1.descending
    }
    /// Place NULL before non-NULL values, including missing joined rows.
    #[must_use]
    pub const fn nulls_first(mut self) -> Self {
        self.1.nulls_first = true;
        self
    }
    /// Place NULL after non-NULL values, regardless of direction.
    #[must_use]
    pub fn nulls_last(mut self) -> Self {
        self.1.nulls_first = false;
        self
    }
}
impl<M: Model> Order<M> {
    pub fn new(field: &Field, descending: bool) -> Result<Self> {
        let direction = if descending {
            SortDirection::DESC
        } else {
            SortDirection::ASC
        };
        Ok(Self(registered::<M>(field)?, direction, PhantomData, None))
    }
}

/// One trusted scope key carried by the transaction. The field *name* may
/// differ between models. Match the registered target table, not just an id.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Scope {
    pub(super) table: &'static str,
    pub(super) key: ObjectId,
}

impl Scope {
    pub(super) fn new<M: Model>(key: impl RecordKey<M>) -> Self {
        Self {
            table: M::TABLE,
            key: key.object_id(),
        }
    }
}

type Restriction = Option<(&'static Field, ObjectId)>;

fn restriction<M: Model>(scope: Option<Scope>) -> Result<Restriction> {
    let Some(name) = M::SCOPE else {
        return Ok(None);
    };
    let scope = scope.ok_or(Error::Forbidden)?;
    let field = M::field(name)?;
    if !matches!(
        (field.kind, scope.key),
        (Kind::Ref, ObjectId::Integer(_)) | (Kind::UuidRef, ObjectId::Uuid(_))
    ) || field.nullable
        || field.target != Some(scope.table)
    {
        return Err(Error::Forbidden);
    }
    Ok(Some((field, scope.key)))
}

enum Expr {
    Constant(bool),
    Eq(&'static Field, Scalar),
    In(&'static Field, Vec<Scalar>),
    Contains(&'static Field, String),
    IContains(&'static Field, String),
    Pg(&'static Field, postgres::Operation, Scalar),
    Compare(&'static Field, Compare, Operand),
    Computed(Box<change::Comparison>),
    And(Arc<Expr>, Arc<Expr>),
    Or(Arc<Expr>, Arc<Expr>),
    // Each item is a separate filter call when a QuerySet becomes a subquery.
    Filters(Vec<Arc<Expr>>),
    Not(Arc<Expr>),
    Exclude(Arc<Expr>),
    Path {
        edges: Vec<paths::Edge>,
        test: Arc<Expr>,
    },
    Related {
        model: TypeId,
        table: &'static str,
        link: subqueries::Link,
        restriction: fn(Option<Scope>) -> Result<Restriction>,
        predicate: Arc<Expr>,
    },
}

impl Expr {
    // Track every column, including tests inside CASE, for resource masks,
    // projected expressions and MySQL's sibling-assignment rule.
    fn visit_local(&self, field: &mut dyn FnMut(&'static Field) -> Result<()>) -> Result<()> {
        match self {
            Self::Constant(_) => Ok(()),
            Self::And(a, b) | Self::Or(a, b) => {
                a.visit_local(field)?;
                b.visit_local(field)
            }
            Self::Not(inner) | Self::Exclude(inner) => inner.visit_local(field),
            Self::Filters(terms) => terms.iter().try_for_each(|term| term.visit_local(field)),
            Self::Related { .. } | Self::Path { .. } => Err(Error::Forbidden),
            Self::Computed(test) => test.visit_local(field),
            Self::Compare(left, _, Operand::Column(right)) => {
                field(left)?;
                field(right)
            }
            Self::Eq(f, _)
            | Self::In(f, _)
            | Self::Contains(f, _)
            | Self::IContains(f, _)
            | Self::Pg(f, ..)
            | Self::Compare(f, _, _) => field(f),
        }
    }
}

// Binding a shared query to a transaction must not copy large IN lists or
// mutate the caller's predicate tree. Nodes are immutable and shared.
pub struct Filter<M>(Arc<Expr>, Marker<M>);

impl<M> Clone for Filter<M> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<M> Filter<M> {
    fn new(expr: Expr) -> Self {
        Self(Arc::new(expr), PhantomData)
    }

    pub fn all() -> Self {
        Self::new(Expr::Constant(true))
    }
    pub fn none() -> Self {
        Self::new(Expr::Constant(false))
    }
    pub fn and(self, other: Self) -> Self {
        Self::new(Expr::And(self.0, other.0))
    }
    pub fn or(self, other: Self) -> Self {
        Self::new(Expr::Or(self.0, other.0))
    }

    // Exclude only matching rows. Unlike SQL NOT, an unknown predicate
    // does not match and therefore leaves the row in the result.
    pub(crate) fn non_matches(self) -> Self {
        Self::new(Expr::Exclude(self.0))
    }

    /// Keep each parent once if any child in the supplied scope exists.
    pub fn related<Child: Model>(
        via: Column<Child, impl Relation<M>>,
        scope: Filter<Child>,
    ) -> Self {
        Self::new(Expr::Related {
            model: TypeId::of::<Child>(),
            table: Child::TABLE,
            link: subqueries::Link::reference::<Child>(via.0, false),
            restriction: restriction::<Child>,
            predicate: scope.0,
        })
    }
}

impl<M> std::ops::Not for Filter<M> {
    type Output = Self;

    fn not(self) -> Self {
        Self::new(Expr::Not(self.0))
    }
}

impl<M: Model> Filter<M> {
    // Keep key lookup in the ordinary filter path, including the resource
    // check for key visibility when the output omits the primary key.
    pub(crate) fn by_id(id: M::Id) -> Result<Self> {
        Ok(Column::<M, M::Id>::__new(M::field("id")?).eq(id))
    }

    /// A user-facing filter can depend only on fields visible on the current
    /// model. Related subqueries require a separately authorized scope.
    pub(crate) fn local_fields(&self) -> Result<Vec<&'static Field>> {
        let mut fields = Vec::new();
        self.0.visit_local(&mut |field| {
            fields.push(field);
            Ok(())
        })?;
        Ok(fields)
    }

    pub fn eq(field: &Field, value: Json) -> Result<Self> {
        let field = registered::<M>(field)?;
        let literal = match (field.kind, value) {
            (Kind::Integer, Json::String(s)) => Scalar::Integer(
                field
                    .integer_literal(&s)
                    .map_err(|_| Error::Invalid(field.name))?,
            ),
            (Kind::Text, Json::String(s)) if !s.contains('\0') => {
                if let Some(rule) = M::text_rule(field.name) {
                    // Query controls use a 400 response. A model name can
                    // differ from the caller's public filter key.
                    Scalar::Text(rule.prepare(s).map_err(|_| Error::Invalid(field.name))?)
                } else {
                    Scalar::Text(s)
                }
            }
            (_, v) => scalar(field, v)?,
        };
        Ok(Self::new(Expr::Eq(field, literal)))
    }

    fn text_field(field: &Field, text: &str) -> Result<&'static Field> {
        let field = registered::<M>(field)?;
        if field.kind != Kind::Text || text.contains('\0') {
            return Err(Error::Invalid(field.name));
        }
        Ok(field)
    }

    // Admin literal search must agree with its post-query row mask recheck.
    // The explicit blank selector also refers to a stored empty string.
    pub(crate) fn exact_text(field: &Field, text: &str) -> Result<Self> {
        let field = Self::text_field(field, text)?;
        Ok(Self::new(Expr::Eq(field, Scalar::Text(text.to_owned()))))
    }

    pub fn contains(field: &Field, text: &str) -> Result<Self> {
        let field = Self::text_field(field, text)?;
        Ok(Self::new(Expr::Contains(field, text.to_owned())))
    }
}

mod page;
pub(crate) use page::ListWindow;
pub use page::Page;

/// A composable, model-scoped query. The source carries the exact
/// application access path. The output determines which operations remain
/// available. Neither changing the result type nor refining a condition
/// can acquire broader access. A stored query does not cache rows.
///
/// `#[queryset(ModelName)]` defines an extension trait and model entry
/// points. Import the trait to chain its methods outside this module.
///
/// ```
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Product", table = "product")]
/// struct Product { id: Key<Self>, active: bool, stock: i64 }
///
/// #[queryset(Product)]
/// impl ProductQueries {
///     pub fn available(self) -> Self {
///         self.filter(|p| p.active & p.stock.gt(0))
///     }
///
///     pub fn scarce(self, maximum: i64) -> Self {
///         self.available().filter(|p| p.stock.lte(maximum))
///     }
/// }
///
/// let all: QuerySet<Product> = Product::available();
/// let selected = Product::filter(|p| p.stock.lt(10)).available();
/// let limited = Product::scarce(2).order_by(|p| p.stock);
/// ```
///
/// A typed selection keeps the source, including an authorized request.
/// Shared reductions delegate to that source's aggregate checks. Only an
/// unprojected model query can execute a model-specific async method.
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Product", table = "product")]
/// #[schema(fields(id, stock))]
/// struct Product { id: Key<Self>, stock: i64 }
/// projection!(Card for Product { stock });
/// #[queryset(Product)]
/// impl ProductQueries {
///     fn cards(self) -> Selected<Product, Card> {
///         self.select::<Card>()
///     }
///     #[aggregate]
///     async fn total_stock(self) -> Result<i64> {
///         Ok(self.aggregate(|p| p.stock.sum()).await?.unwrap_or(0))
///     }
///     async fn least(self) -> Result<Option<Product>> {
///         self.order_by(|p| p.stock.asc()).first().await
///     }
/// }
/// async fn example(mut stock: impl ReadScope<Product>) -> Result<()> {
///     let page = stock.branch().cards().page(1).await?;
///     let total = stock.total_stock().await?;
///     let first = Product::filter(|p| p.stock.gt(0)).least().await?;
///     Ok(())
/// }
/// ```
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Item", table = "shop_item")]
/// struct Item { id: Key<Self> }
/// #[queryset(Item)]
/// impl ItemQueries {
///     async fn raw_row(self) -> Result<Option<Item>> { self.first().await }
/// }
/// async fn forbidden(scope: impl ReadScope<Item>) -> Result<Option<Item>> {
///     scope.raw_row().await
/// }
/// ```
///
/// Built-in names are reserved because a by-value method can hide a
/// borrowed read, even on a generic [crate::ReadScope]. The declaration
/// itself is rejected before a caller can accidentally change the query.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Item", table = "item")]
/// struct Item { id: Key<Self> }
/// #[queryset(Item)]
/// impl ItemQueries {
///     fn count(self) -> Self { self }
/// }
/// ```
///
/// Fields and free functions may still use these names. A helper generic
/// over [crate::data::QueryScope] can preserve the source and its existing conditions.
///
/// ```
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Item", table = "item")]
/// struct Item { id: Key<Self>, count: i64, select: bool }
///
/// fn count<Q: QueryScope<Item>>(items: Q, minimum: i64) -> Q {
///     items.filter_expr(Item::COUNT.gte(minimum))
/// }
///
/// #[queryset(Item)]
/// impl ItemQueries {
/// #   #[cfg(any())]
/// #   pub fn count(self) -> Self { self }
///     pub fn with_count(self, minimum: i64) -> Self {
///         count(self, minimum)
///     }
/// }
///
/// let items = Item::filter(|i| i.select).with_count(3);
/// let ordered = Item::with_count(5).order_by(|i| i.count);
/// async fn total(items: impl ReadScope<Item>) -> Result<i64> {
///     items.with_count(3).count().await
/// }
/// ```
///
/// A named query must work on the caller's source. It cannot replace
/// a resource or an already filtered branch with a new storage query.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Product", table = "product")]
/// struct Product { id: Key<Self> }
/// #[queryset(Product)]
/// impl ProductQueries {
///     pub fn unrestricted(self) -> Self { Product::query() }
/// }
/// ```
#[must_use]
pub struct QuerySet<M, S = ModelSource<M>, R = ModelRowsOutput> {
    pub(crate) source: S,
    marker: Marker<(M, R)>,
}

impl<M, S, R> QuerySet<M, S, R> {
    pub(crate) fn from_source(source: S) -> Self {
        Self {
            source,
            marker: PhantomData,
        }
    }
}

#[doc(hidden)]
pub struct ModelRowsOutput;

/// The unbound storage source. The mandatory scope is always ANDed
/// with subsequent predicates, including across an explicit branch.
#[doc(hidden)]
pub struct ModelSource<M> {
    organization: Option<Scope>,
    scope: Filter<M>,
    filters: Vec<Filter<M>>,
    order: Vec<Order<M>>,
    // Child queries are shared until this branch registers another path.
    loads: Option<Arc<load::Plan>>,
    pub(super) fetch_mode: super::FetchMode,
}

impl<M> Clone for QuerySet<M> {
    fn clone(&self) -> Self {
        self.branch(None)
    }
}

impl<M> QuerySet<M> {
    // Copy only the handles to immutable predicates. Collecting once leaves
    // space for the new condition even when the base filters fill their Vec.
    fn branch(&self, extra: Option<Filter<M>>) -> Self {
        Self::from_source(ModelSource {
            organization: self.source.organization,
            scope: self.source.scope.clone(),
            filters: self.source.filters.iter().cloned().chain(extra).collect(),
            order: self.source.order.clone(),
            loads: self.source.loads.clone(),
            fetch_mode: self.source.fetch_mode,
        })
    }
}

impl<M: Entity> QuerySet<M> {
    pub fn new(scope: Filter<M>) -> Self {
        Self::from_source(ModelSource {
            organization: None,
            scope,
            filters: Vec::new(),
            order: Vec::new(),
            loads: None,
            fetch_mode: super::FetchMode::Single,
        })
    }
    /// Return a narrower branch, keeping this query and its ordering reusable.
    /// Use [Self::filter] to extend a chain when the original is no longer needed.
    #[must_use]
    pub fn refine(&self, condition: Filter<M>) -> Self {
        self.branch(Some(condition))
    }

    #[must_use]
    pub fn filter_expr(mut self, condition: impl Into<Filter<M>>) -> Self {
        self.source.filters.push(condition.into());
        self
    }
    crate::data::column_selectors!(M);

    // Even an EXISTS nested under OR or NOT can reveal protected rows.
    pub(super) fn check_dependencies(&self, storage: &HashSet<TypeId>) -> Result<()>
    where
        M: Model,
    {
        if !self.all_relations(|model, _| storage.contains(&model)) {
            return Err(Error::Forbidden);
        }
        // A count, existence probe or exact key lookup can skip ORDER BY.
        // Check all caller terms even after a primary-key tie breaker.
        for &term in self.row_order() {
            if self.source.order.is_empty() {
                let field = registered::<M>(term.local_field()?)?;
                if !M::COLUMNS.contains(&field.column) {
                    return Err(Error::Forbidden);
                }
            }
            if let Some(path) = term.3
                && !path.allowed(term.field(), storage)
            {
                return Err(Error::Forbidden);
            }
            check_sortable(term.field())?;
        }
        Ok(())
    }

    fn all_relations(&self, permits: impl Fn(TypeId, &str) -> bool) -> bool {
        fn allowed(expr: &Expr, permits: &impl Fn(TypeId, &str) -> bool) -> bool {
            match expr {
                Expr::Path { edges, test } => {
                    edges.iter().all(|edge| permits(edge.model, edge.table))
                        && allowed(test, permits)
                }
                Expr::Filters(terms) => terms.iter().all(|term| allowed(term, permits)),
                Expr::Related {
                    model,
                    table,
                    predicate,
                    ..
                } => permits(*model, table) && allowed(predicate, permits),
                Expr::And(a, b) | Expr::Or(a, b) => allowed(a, permits) && allowed(b, permits),
                Expr::Not(child) | Expr::Exclude(child) => allowed(child, permits),
                Expr::Computed(test) => test.visit_local(&mut |_| Ok(())).is_ok(),
                Expr::Constant(_)
                | Expr::Eq(..)
                | Expr::In(..)
                | Expr::Contains(..)
                | Expr::IContains(..)
                | Expr::Pg(..)
                | Expr::Compare(..) => true,
            }
        }
        allowed(&self.source.scope.0, &permits)
            && self.source.filters.iter().all(|f| allowed(&f.0, &permits))
    }
}

impl<M: Model> QuerySet<M> {
    // Resolve only at the row boundary. A projection, aggregate or ranking
    // that has its own output grain must only see the caller's explicit keys.
    fn row_order(&self) -> &[Order<M>] {
        if self.source.order.is_empty() {
            M::DEFAULT_ORDER
        } else {
            &self.source.order
        }
    }

    fn predicates(&self, sql: &mut Sql, dialect: Dialect) -> Result<()> {
        sql.push(" WHERE ");
        self.conditions(sql, dialect, 0)
    }

    fn write_predicates(&self, sql: &mut Sql, dialect: Dialect) -> Result<()> {
        if dialect == Dialect::Postgres || self.all_relations(|_, table| table != M::TABLE) {
            return self.predicates(sql, dialect);
        }
        // Freeze the *whole* match set before changing the first row. A
        // self-read inside OR or a nullable FK test can be evaluated after
        // earlier rows have already changed. DISTINCT prevents MySQL from
        // merging this derived table into the mutation (error 1093).
        sql.push(" WHERE q0.id IN (SELECT matched.id FROM (SELECT DISTINCT q0.id FROM ")
            .push(ident(M::TABLE))
            .push(" AS q0");
        self.predicates(sql, dialect)?;
        sql.push(") AS matched)");
        Ok(())
    }

    fn conditions(&self, sql: &mut Sql, dialect: Dialect, level: usize) -> Result<()> {
        // Internal resource reads and mutations do not go through
        // Transaction::prepare. Never execute an unbound scoped plan.
        if M::SCOPE.is_some() && self.source.organization.is_none() {
            return Err(Error::Forbidden);
        }
        predicate(
            sql,
            dialect,
            self.source.organization,
            &self.source.scope.0,
            level,
        )?;
        for filter in &self.source.filters {
            sql.push(" AND ");
            predicate(sql, dialect, self.source.organization, &filter.0, level)?;
        }
        Ok(())
    }

    fn order(&self, sql: &mut Sql, dialect: Dialect) -> Result<()> {
        sql.push(" ORDER BY ");
        self.order_terms(sql, dialect, 0)
    }

    fn order_terms(&self, sql: &mut Sql, dialect: Dialect, level: usize) -> Result<()> {
        self.order_with(sql, dialect, level, None)
    }

    fn order_with(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
        aliases: Option<&dyn paths::Aliases>,
    ) -> Result<()> {
        if !self.write_order_with(sql, dialect, level, true, aliases, self.row_order())? {
            Self::implicit_order(sql, level);
        }
        Ok(())
    }

    fn implicit_order(sql: &mut Sql, level: usize) {
        sql.push(format!("q{level}.id ASC"));
    }

    // An explicit primary key makes all following order terms redundant.
    // Otherwise leave room for the next table's terms or the key tie-breaker.
    fn explicit_order(&self, sql: &mut Sql, dialect: Dialect, level: usize) -> Result<bool> {
        self.write_order(sql, dialect, level, true)
    }

    // Ranking without the implicit key must leave peers tied.
    fn write_order(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
        more: bool,
    ) -> Result<bool> {
        self.write_order_with(sql, dialect, level, more, None, &self.source.order)
    }

    fn write_order_with(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
        more: bool,
        aliases: Option<&dyn paths::Aliases>,
        order: &[Order<M>],
    ) -> Result<bool> {
        for (i, &Order(field, direction, _, path)) in order.iter().enumerate() {
            if i > 0 {
                sql.push(", ");
            }
            if let Some(path) = path {
                direction.write(sql, dialect, true, |sql| {
                    path.write(
                        sql,
                        dialect,
                        level,
                        self.source.organization,
                        field,
                        aliases,
                    )
                })?;
                // Many parents may point at the same related primary key.
                continue;
            }
            order_term(sql, dialect, level, field, direction, field.nullable)?;
            if field.kind.is_key() {
                return Ok(true);
            }
        }
        if more && !order.is_empty() {
            sql.push(", ");
        }
        Ok(false)
    }

    fn select_sql(&self, dialect: Dialect, projection: &'static str) -> Result<Sql> {
        let mut sql = db::query(projection);
        sql.push(" FROM ").push(ident(M::TABLE)).push(" AS q0");
        self.predicates(&mut sql, dialect)?;
        Ok(sql)
    }

    pub(super) fn count_sql(&self, dialect: Dialect) -> Result<Sql> {
        self.select_sql(dialect, "SELECT COUNT(*)")
    }

    pub(crate) async fn count_on(&self, conn: &mut Conn) -> Result<i64> {
        Ok(self
            .count_sql(conn.dialect())?
            .scalar::<i64>()
            .fetch_one(conn)
            .await?)
    }

    pub(crate) async fn exists_on(&self, conn: &mut Conn) -> Result<bool> {
        let mut sql = self.select_sql(conn.dialect(), "SELECT 1")?;
        sql.push(" LIMIT 1");
        Ok(sql.fetch_optional(conn).await?.is_some())
    }

    pub(crate) async fn keys_on(&self, conn: &mut Conn) -> Result<Vec<M::Id>> {
        let mut sql = self.select_sql(conn.dialect(), "SELECT q0.id")?;
        self.order(&mut sql, conn.dialect())?;
        sql.collect_rows(conn, |row| M::Id::read(&Row(row), "id"))
            .await
    }
}

fn check_sortable(field: &Field) -> Result<()> {
    if field.kind == Kind::Document {
        return Err(Error::Invalid("JSON document ordering"));
    }
    Ok(())
}

fn order_term(
    sql: &mut Sql,
    dialect: Dialect,
    level: usize,
    field: &Field,
    direction: SortDirection,
    nullable: bool,
) -> Result<()> {
    check_sortable(field)?;
    let column = format!("q{level}.{}", ident(field.column));
    direction.column(sql, dialect, &column, nullable)
}

pub(super) fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub(super) fn bind_key(sql: &mut Sql, key: ObjectId, driver: Dialect, native: bool) {
    match key {
        ObjectId::Integer(key) => sql.push_bind(key.get()),
        ObjectId::Uuid(key) if native && driver == Dialect::Postgres => sql
            .push("CAST(")
            .push_bind(key.to_string())
            .push(" AS UUID)"),
        ObjectId::Uuid(key) => sql.push_bind(key.to_string()),
    };
}

fn bind(sql: &mut Sql, dialect: Dialect, field: &Field, value: &Scalar) -> Result<()> {
    if field.native
        && let Scalar::Integer(raw) = value
    {
        super::native::validate_raw(dialect, field.kind, *raw)?;
    }
    if field.native
        && field.kind == Kind::Document
        && dialect != Dialect::Sqlite
        && let Scalar::Text(text) = value
    {
        super::native::validate_document(dialect, &text.parse()?)
            .map_err(|code| Error::field(field.name, code))?;
    }
    super::native::store(sql, dialect, field.kind, field.native, |sql| {
        bind_value(sql, field.kind, field.name, value)
    })
}

fn bind_value(sql: &mut Sql, kind: Kind, name: &'static str, value: &Scalar) -> Result<()> {
    // PostgreSQL checks the physical parameter type even for NULL.
    match value {
        Scalar::Null
            if matches!(
                kind,
                Kind::Text
                    | Kind::Document
                    | Kind::UuidRef
                    | Kind::UuidKey
                    | Kind::WideDecimal { .. }
                    | Kind::Pg(_)
            ) =>
        {
            sql.push_bind(None::<String>)
        }
        Scalar::Null if kind == Kind::Float => sql.push_bind(None::<f64>),
        Scalar::Null if kind == Kind::Binary => sql.push_bind(None::<Vec<u8>>),
        Scalar::Binary(bytes) => sql.push_bind(bytes.as_slice()),
        Scalar::Float(bits) if f64::from_bits(*bits).is_finite() => {
            sql.push_bind(f64::from_bits(*bits))
        }
        Scalar::Float(_) => return Err(Error::Invalid(name)),
        Scalar::Null => sql.push_bind(None::<i64>),
        Scalar::Integer(n) => sql.push_bind(*n),
        Scalar::Text(s) if s.contains('\0') => return Err(Error::Invalid(name)),
        Scalar::Text(s) => sql.push_bind(s.as_str()),
        Scalar::Bool(b) => sql.push_bind(i64::from(*b)),
        Scalar::Rejected(code) => return Err(Error::field(name, code)),
    };
    Ok(())
}

fn predicate(
    sql: &mut Sql,
    dialect: Dialect,
    organization: Option<Scope>,
    expr: &Expr,
    level: usize,
) -> Result<()> {
    let col = |field: &Field| format!("q{level}.{}", ident(field.column));
    sql.push("(");
    match expr {
        Expr::Constant(b) => {
            sql.push(if *b { "1 = 1" } else { "1 = 0" });
        }
        Expr::Eq(field, Scalar::Null) => {
            sql.push(col(field)).push(" IS NULL");
        }
        Expr::Eq(field, _) | Expr::In(field, _) | Expr::Contains(field, _)
            if field.kind == Kind::Document =>
        {
            return Err(Error::Invalid("JSON document comparison"));
        }
        Expr::Eq(field, value) => {
            sql.push(col(field)).push(" = ");
            bind(sql, dialect, field, value)?;
        }
        Expr::In(_, values) if values.is_empty() => {
            sql.push("1 = 0");
        }
        Expr::In(field, values) => {
            sql.push(col(field)).push(" IN (");
            for (i, value) in values.iter().enumerate() {
                if i > 0 {
                    sql.push(",");
                }
                bind(sql, dialect, field, value)?;
            }
            sql.push(")");
        }
        Expr::Computed(test) => test.render(sql, dialect, level)?,
        Expr::Compare(field, op, value) => {
            if let Operand::Column(other) = value
                && field.native != other.native
            {
                sql.push(field.expression(dialect, level))
                    .push(op.sql())
                    .push(other.expression(dialect, level));
            } else {
                sql.push(col(field)).push(op.sql());
                match value {
                    Operand::Column(other) => {
                        sql.push(col(other));
                    }
                    Operand::Value(scalar) => bind(sql, dialect, field, scalar)?,
                }
            }
        }
        Expr::IContains(field, value) => {
            comparison::insensitive(sql, dialect, field, &col(field), value)?
        }
        Expr::Pg(field, op, value) => {
            postgres::render(sql, dialect, &col(field), field, *op, value)?
        }
        Expr::Contains(field, value) => {
            // Avoid LIKE escaping and case-folding, including for '%' and '_'.
            if value.contains('\0') {
                return Err(Error::Invalid(field.name));
            }
            match dialect {
                Dialect::Sqlite => sql.push("instr(").push(col(field)),
                Dialect::Postgres => sql.push("strpos(").push(col(field)),
                Dialect::MySql => sql.push("instr(CAST(").push(col(field)).push(" AS BINARY)"),
            };
            sql.push(",").push_bind(value.as_str()).push(") > 0");
        }
        Expr::And(..) | Expr::Or(..) | Expr::Path { .. } => {
            paths::filters::render(sql, dialect, organization, expr, level)?;
        }
        Expr::Filters(terms) => {
            // A reused child query formerly folded its scope and filters
            // from the left. Preserve that cursor identity while each call
            // still compiles its own independent relationship bindings.
            for _ in 2..terms.len() {
                sql.push("(");
            }
            for (index, term) in terms.iter().enumerate() {
                if index != 0 {
                    sql.push(" AND ");
                }
                predicate(sql, dialect, organization, term, level)?;
                if index > 0 && index + 1 < terms.len() {
                    sql.push(")");
                }
            }
        }
        Expr::Not(child) => {
            sql.push("NOT ");
            predicate(sql, dialect, organization, child, level)?;
        }
        Expr::Exclude(child) => {
            // Test the full predicate once, including NULL operands in AND/OR.
            // Tenant, parent and visibility guards are outside this node.
            predicate(sql, dialect, organization, child, level)?;
            sql.push(" IS NOT TRUE");
        }
        Expr::Related {
            table,
            link,
            restriction,
            predicate: child,
            ..
        } => {
            let next = level + 1;
            link.open(sql, dialect, level, table, child)?;
            if let Some((field, key)) = restriction(organization)? {
                sql.push(format!("q{next}.{} = ", ident(field.column)));
                bind_key(sql, key, dialect, field.native);
                sql.push(" AND ");
            }
            predicate(sql, dialect, organization, child, next)?;
            link.close(sql);
        }
    }
    sql.push(")");
    Ok(())
}

fn validate_literal(
    field: &Field,
    value: &Scalar,
    text_rule: Option<super::TextRule>,
    validator: Option<super::FieldValidator>,
) -> Result<()> {
    match (field.kind, value) {
        (_, Scalar::Null) if field.nullable => (),
        (_, Scalar::Rejected(code)) => return Err(Error::field(field.name, code)),
        (Kind::Text, Scalar::Text(text)) => {
            field.validate_text(text)?;
            // Explicit storage() and expression literals can supply a
            // plain String. Do not let them bypass the model's rule.
            if text_rule.is_some_and(|rule| !rule.accepts_stored(text)) {
                return Err(Error::Invalid(field.name));
            }
        }
        (Kind::Float, Scalar::Float(bits)) if f64::from_bits(*bits).is_finite() => (),
        (Kind::Binary, Scalar::Binary(_)) => (),
        (Kind::WideDecimal { precision, scale }, Scalar::Text(raw)) => {
            super::wide::decode(raw, precision, scale)?;
        }
        (Kind::Bool, Scalar::Bool(_)) | (Kind::Document, Scalar::Text(_)) => (),
        (Kind::Pg(kind), Scalar::Text(text)) => {
            kind.normalize(serde_json::from_str(text)?, false)?;
        }
        (Kind::Integer, Scalar::Integer(n)) => field
            .validate_integer(*n)
            .map_err(|_| Error::Invalid(field.name))?,
        (
            Kind::Date | Kind::LocalTime | Kind::UtcDateTime | Kind::Decimal { .. },
            Scalar::Integer(n),
        ) => {
            let (min, max) = field.kind.encoded_range()?;
            if !(min..=max).contains(n) {
                return Err(Error::Invalid(field.name));
            }
        }
        (Kind::Ref, Scalar::Integer(n)) if *n > 0 => (),
        (Kind::UuidRef, Scalar::Text(s)) if s.parse::<UuidKey<()>>().is_ok() => (),
        _ => return Err(Error::Invalid(field.name)),
    }
    if let Some(validate) = validator {
        validate(value).map_err(|code| {
            Error::Validation(vec![
                field.input_error(crate::FieldError::new(field.name, code)),
            ])
        })?;
    }
    Ok(())
}

fn validate<M: Model>(values: &[Assignment<M>], insert: bool) -> Result<()> {
    let mut seen = BTreeSet::new();
    for Assignment(field, node, _) in values {
        registered::<M>(field)?;
        if !insert && M::SCOPE == Some(field.name) {
            return Err(Error::Forbidden);
        }
        if !seen.insert(field.name) || field.managed_value() {
            return Err(Error::Invalid(field.name));
        }
        let Node::Literal(value) = node else {
            if insert {
                return Err(Error::Invalid("row expression on insert"));
            }
            // An arbitrary SQL expression cannot run a Rust value codec.
            // Reject before changing any rows, including bulk updates.
            if M::validator(field.name).is_some() {
                return Err(Error::Invalid("expression for a validated field"));
            }
            if M::text_rule(field.name).is_some() {
                return Err(Error::Invalid("expression for a custom text field"));
            }
            continue;
        };
        validate_literal(
            field,
            value,
            M::text_rule(field.name),
            M::validator(field.name),
        )?;
    }
    for Assignment(field, node, _) in values {
        if !matches!(node, Node::Literal(_)) {
            node.check::<M>(field, &seen)?;
        }
    }
    if insert {
        validate_omissions(M::FIELDS, &seen, M::validator)?;
    } else if values.is_empty() && !M::FIELDS.iter().any(|f| f.kind == Kind::Revision) {
        return Err(Error::Invalid("empty update"));
    }
    Ok(())
}

// Scalar and tuple identities share omission semantics. A missing nullable
// value is validated as NULL only when no default supplies a value.
fn validate_omissions(
    fields: &[Field],
    seen: &BTreeSet<&str>,
    validator: fn(&str) -> Option<super::FieldValidator>,
) -> Result<()> {
    for field in fields {
        if seen.contains(field.name) {
            continue;
        }
        if let Some(error) = field.check_null(field.name, validator(field.name)) {
            return Err(Error::Validation(vec![error]));
        }
        if field.required_on_create() && !field.kind.is_key() && field.kind != Kind::Revision {
            return Err(Error::Invalid(field.name));
        }
    }
    Ok(())
}

mod unique;
pub(super) use unique::Unique;
mod batch;
mod through;
pub(super) use batch::{GROUP_BINDS, insert_with_target};

// Factories run only on omitted values, inside the actual write unit.
// The resulting assignments still pass ordinary storage validation.
fn apply_factories<M>(
    values: &mut Vec<Assignment<M>>,
    fields: &'static [Field],
    generate: fn(&str) -> Option<Result<Scalar>>,
) -> Result<()> {
    for field in fields.iter().filter(|field| field.factory) {
        if !values.iter().any(|a| a.0.name == field.name) {
            values.push(Assignment(
                field,
                Node::Literal(generate(field.name).ok_or(Error::Invalid(field.name))??),
                PhantomData,
            ));
        }
    }
    Ok(())
}

fn prepare_insert<M: Model>(
    values: &mut Vec<Assignment<M>>,
    organization: Option<Scope>,
    clock: clock::WriteTime,
) -> Result<Option<M::Id>> {
    if let Some((field, key)) = restriction::<M>(organization)? {
        let expected = key.scalar();
        match values.iter().find(|a| a.0.name == field.name) {
            None => values.push(Assignment(field, Node::Literal(expected), PhantomData)),
            Some(Assignment(_, Node::Literal(value), _)) if *value == expected => {}
            Some(_) => return Err(Error::Forbidden),
        }
    }
    apply_factories(values, M::FIELDS, M::insert_default)?;
    // Reject caller-supplied primary keys before inserting our own. An
    // integer key is left to the engine, including in multi-row inserts.
    validate(values, true)?;
    clock.insert(values);
    let id = M::field("id")?;
    if id.kind != M::Id::KIND {
        return Err(Error::Invalid("id"));
    }
    if id.kind == Kind::UuidKey {
        let generated = M::Id::from_object_id(ObjectId::Uuid(UuidKey::new_v4()?))?;
        values.push(Assignment(
            id,
            Node::Literal(generated.scalar()),
            PhantomData,
        ));
        return Ok(Some(generated));
    }
    Ok(None)
}

// Keep the prepared statement's result columns stable while another
// deployment adds an optional field. RETURNING * changes shape even
// for an old application whose input and decoder have not changed.
fn returning<M: Model>(sql: &mut Sql, dialect: Dialect) {
    sql.push(" RETURNING ");
    for (i, field) in M::FIELDS.iter().enumerate() {
        if i != 0 {
            sql.push(",");
        }
        sql.push(field.projected(dialect, ""));
    }
}

pub(super) async fn insert_scoped<M: Model>(
    conn: &mut Conn,
    mut values: Vec<Assignment<M>>,
    organization: Option<Scope>,
) -> Result<M> {
    let generated = prepare_insert(
        &mut values,
        organization,
        clock::WriteTime::creation::<M>()?,
    )?;
    let mut sql = db::query("INSERT INTO ");
    sql.push(ident(M::TABLE));
    if values.is_empty() {
        sql.push(if conn.dialect() == Dialect::MySql {
            " () VALUES ()"
        } else {
            " DEFAULT VALUES"
        });
    } else {
        sql.push(" (")
            .push(
                values
                    .iter()
                    .map(|a| ident(a.0.column))
                    .collect::<Vec<_>>()
                    .join(","),
            )
            .push(") VALUES (");
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                sql.push(",");
            }
            bind(&mut sql, conn.dialect(), value.0, value.1.literal()?)?;
        }
        sql.push(")");
    }
    if conn.dialect() == Dialect::MySql {
        let result = sql.execute(&mut *conn).await?;
        if result.rows_affected() != 1 {
            return Err(Error::Storage);
        }
        let id = match generated {
            Some(id) => id,
            None => M::Id::from_object_id(ObjectId::Integer(Key::new(
                result.last_insert_id().ok_or(Error::Storage)?,
            )?))?,
        };
        return read_written::<M>(conn, id, organization).await;
    }
    returning::<M>(&mut sql, conn.dialect());
    M::decode(&Row(sql.fetch_one(conn).await?))
}

// MySQL has no RETURNING. This lookup is valid only after exactly one
// successful write on this transaction's connection. Use its known key:
// applying the original predicate again could reject the row just changed.
// The service separately projects the result under the current read policy.
async fn read_written<M: Model>(
    conn: &mut Conn,
    id: M::Id,
    organization: Option<Scope>,
) -> Result<M> {
    QuerySet::<M>::new(Filter::all())
        .in_scope(organization)?
        .get_for_update(conn, id)
        .await
}

fn paging(number: u32, size: u32) -> Result<(i64, i64)> {
    if number == 0 || size == 0 {
        return Err(Error::Invalid("page"));
    }
    let offset = i64::from(number - 1)
        .checked_mul(i64::from(size))
        .ok_or(Error::Invalid("page"))?;
    Ok((i64::from(size) + 1, offset))
}

pub(super) fn decode_page<T>(
    rows: Vec<db::Row>,
    number: u32,
    size: u32,
    decode: impl Fn(&Row) -> Result<T>,
) -> Result<Page<T>> {
    let (items, has_next) = decode_window(rows, size, decode)?;
    Ok(Page {
        items,
        page: number,
        has_next,
    })
}

fn decode_window<T>(
    rows: Vec<db::Row>,
    size: u32,
    decode: impl Fn(&Row) -> Result<T>,
) -> Result<(Vec<T>, bool)> {
    let has_next = rows.len() > size as usize;
    let items = rows
        .into_iter()
        .take(size as usize)
        .map(|row| decode(&Row(row)))
        .collect::<Result<_>>()?;
    Ok((items, has_next))
}

impl<M: Model> QuerySet<M> {
    /// Bind a plan to the current organization, including its subqueries.
    pub(crate) fn for_organization(
        self,
        selected: Option<(&'static str, ObjectId)>,
    ) -> Result<Self> {
        self.in_scope(selected.map(|(table, key)| Scope { table, key }))
    }

    /// Bind at execution so the same plan can be used in different transactions.
    /// Scope is a separate AND term, never inside the caller's OR or NOT.
    pub(super) fn in_scope(mut self, organization: Option<Scope>) -> Result<Self> {
        if self.source.organization.is_some() {
            if self.source.organization != organization {
                return Err(Error::Forbidden);
            }
            return Ok(self);
        }
        self.source.organization = organization;
        if let Some((field, key)) = restriction::<M>(organization)? {
            self.source
                .filters
                .push(Filter::new(Expr::Eq(field, key.scalar())));
        }
        Ok(self)
    }

    /// Native existing-table reads project just the declared columns into
    /// the representation consumed by the ordinary predicates and decoder.
    /// No raw physical relation may enter the scope through a subquery.
    pub(super) fn native_rows(
        &self,
        dialect: Dialect,
        projection: String,
        page: Option<(u32, u32)>,
    ) -> Result<Sql> {
        for condition in std::iter::once(&self.source.scope).chain(&self.source.filters) {
            condition
                .0
                .visit_local(&mut |field| registered::<M>(field).map(drop))?;
        }
        for order in self.row_order() {
            registered::<M>(order.local_field()?)?;
        }
        let mut sql = db::query("SELECT ");
        if M::FIELDS
            .iter()
            .any(|field| matches!(field.kind, Kind::Pg(_)))
        {
            // NativeRead converts portable adapters on its inner row. A
            // Pg collection stays native in predicates and is projected
            // to its stable wire representation only on the outer row.
            for (i, field) in M::FIELDS.iter().enumerate() {
                if i != 0 {
                    sql.push(",");
                }
                sql.push(field.projected(dialect, "q0."));
            }
        } else {
            sql.push("q0.*");
        }
        sql.push(" FROM (SELECT ");
        sql.push(projection)
            .push(" FROM ")
            .push(ident(M::TABLE))
            .push(" AS native_source) AS q0");
        self.predicates(&mut sql, dialect)?;
        self.order(&mut sql, dialect)?;
        if let Some((number, size)) = page {
            let (count, offset) = paging(number, size)?;
            sql.push(" LIMIT ")
                .push_bind(count)
                .push(" OFFSET ")
                .push_bind(offset);
        }
        aggregate::check_binds(&sql, dialect)?;
        Ok(sql)
    }

    pub(super) fn rows(
        &self,
        dialect: Dialect,
        joins: &[(&Field, &str)],
        id: Option<M::Id>,
        limit: Option<(i64, i64)>,
    ) -> Result<Sql> {
        self.select_rows(dialect, M::FIELDS.iter(), joins, id, limit)
    }

    fn select_rows(
        &self,
        dialect: Dialect,
        fields: impl Iterator<Item = &'static Field>,
        joins: &[(&Field, &str)],
        id: Option<M::Id>,
        limit: Option<(i64, i64)>,
    ) -> Result<Sql> {
        self.select_including(dialect, fields, joins, id, limit, None)
    }

    fn select_including(
        &self,
        dialect: Dialect,
        fields: impl Iterator<Item = &'static Field>,
        joins: &[(&Field, &str)],
        id: Option<M::Id>,
        limit: Option<(i64, i64)>,
        leaf: Option<&JoinedLeaf<'_>>,
    ) -> Result<Sql> {
        let mut sql = self.row_projection(dialect, fields, joins, None)?;
        if let Some(leaf) = leaf {
            leaf.project(&mut sql, dialect);
        }
        if dialect == Dialect::MySql
            && id.is_none()
            && let Some((count, offset)) = limit
            && (!joins.is_empty() || leaf.is_some())
            && self.all_relations(|_, _| false)
        {
            // These joins only project fields through a single FK to the
            // target key. Neither filtering nor ordering depends on the
            // joined alias. Page narrow keys before fetching wide columns.
            sql.push(" FROM (SELECT q0.id FROM ")
                .push(ident(M::TABLE))
                .push(" AS q0");
            self.predicates(&mut sql, dialect)?;
            for &(field, _) in joins {
                if !field.nullable {
                    // Preserve the original inner join even with missing
                    // targets. A left join never removes a parent row.
                    sql.push(" AND EXISTS (SELECT 1 FROM ")
                        .push(ident(field.target.ok_or(Error::Invalid("relation"))?))
                        .push(" AS target_key WHERE target_key.id = q0.")
                        .push(ident(field.column))
                        .push(")");
                }
            }
            self.order(&mut sql, dialect)?;
            sql.push(" LIMIT ")
                .push_bind(count)
                .push(" OFFSET ")
                .push_bind(offset);
            sql.push(") AS page_keys JOIN ")
                .push(ident(M::TABLE))
                .push(" AS q0 ON q0.id = page_keys.id");
            Self::projection_joins(&mut sql, joins)?;
            if let Some(leaf) = leaf {
                leaf.join(&mut sql, dialect)?;
            }
            self.order(&mut sql, dialect)?;
            return Ok(sql);
        }
        self.row_source(&mut sql, dialect, joins, leaf)?;
        if let Some(id) = id {
            sql.push(" AND q0.id = ");
            bind_key(&mut sql, id.object_id(), dialect, M::field("id")?.native);
        } else {
            self.order(&mut sql, dialect)?;
        }
        if let Some((n, offset)) = limit {
            sql.push(" LIMIT ")
                .push_bind(n)
                .push(" OFFSET ")
                .push_bind(offset);
        }
        Ok(sql)
    }

    fn row_selection(
        &self,
        dialect: Dialect,
        fields: impl Iterator<Item = &'static Field>,
        joins: &[(&Field, &str)],
        partition: Option<&Field>,
    ) -> Result<Sql> {
        let mut sql = self.row_projection(dialect, fields, joins, partition)?;
        self.row_source(&mut sql, dialect, joins, None)?;
        Ok(sql)
    }

    fn row_source(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        joins: &[(&Field, &str)],
        leaf: Option<&JoinedLeaf<'_>>,
    ) -> Result<()> {
        sql.push(" FROM ").push(ident(M::TABLE)).push(" AS q0");
        Self::projection_joins(sql, joins)?;
        if let Some(leaf) = leaf {
            leaf.join(sql, dialect)?;
        }
        self.predicates(sql, dialect)
    }

    fn row_projection(
        &self,
        dialect: Dialect,
        fields: impl Iterator<Item = &'static Field>,
        joins: &[(&Field, &str)],
        partition: Option<&Field>,
    ) -> Result<Sql> {
        let mut sql = db::query(if partition.is_some() {
            "SELECT * FROM (SELECT "
        } else {
            "SELECT "
        });
        sql.push(
            fields
                .map(|f| f.projected(dialect, "q0."))
                .collect::<Vec<_>>()
                .join(","),
        );
        for (index, &(field, projection)) in joins.iter().enumerate() {
            let field = registered::<M>(field)?;
            if !field.kind.is_ref()
                || !field.related.contains(&projection)
                || !field.target_columns.contains(&projection)
            {
                return Err(Error::Invalid("projection"));
            }
            // Projection slots are positional. Distinct aliases also keep
            // lookup by a model column name unambiguous on every driver.
            sql.push(format!(", rel{index}."))
                .push(ident(projection))
                .push(format!(r#" AS "$relation{index}""#));
        }
        if let Some(parent) = partition {
            sql.push(", ");
            self.write_rank(
                &mut sql,
                dialect,
                Ranking::RowNumber,
                &format!("q0.{}", ident(parent.column)),
            )?;
            sql.push(r#" AS "$position""#);
        }
        Ok(sql)
    }

    fn projection_joins(sql: &mut Sql, joins: &[(&Field, &str)]) -> Result<()> {
        for (index, &(field, _)) in joins.iter().enumerate() {
            let target = field.target.ok_or(Error::Invalid("relation"))?;
            sql.push(if field.nullable {
                " LEFT JOIN "
            } else {
                " JOIN "
            })
            .push(ident(target))
            .push(format!(" AS rel{index} ON q0."))
            .push(ident(field.column))
            .push(format!(" = rel{index}.id"));
        }
        Ok(())
    }

    pub(crate) async fn get_on(&self, conn: &mut Conn, id: M::Id) -> Result<M> {
        let sql = self.rows(conn.dialect(), &[], Some(id), None)?;
        M::decode(&Row(sql.fetch_one(conn).await?))
    }

    /// Lock a scoped row before checking the policy for a write. SQLite's
    /// equivalent protection is its transaction-wide write reservation.
    pub(crate) async fn get_for_update(&self, conn: &mut Conn, id: M::Id) -> Result<M> {
        let mut sql = self.rows(conn.dialect(), &[], Some(id), None)?;
        sql.push(conn.dialect().for_update());
        M::decode(&Row(sql.fetch_one(conn).await?))
    }

    pub(crate) async fn get_with(
        &self,
        conn: &mut Conn,
        id: M::Id,
        joins: &[(&Field, &str)],
    ) -> Result<Joined<M>> {
        let sql = self.rows(conn.dialect(), joins, Some(id), None)?;
        decode_join(&Row(sql.fetch_one(conn).await?), joins)
    }

    pub(crate) async fn one_on(&self, conn: &mut Conn) -> Result<M> {
        self.single(conn, false).await
    }

    pub(super) async fn single(&self, conn: &mut Conn, lock: bool) -> Result<M> {
        let mut sql = self.rows(conn.dialect(), &[], None, Some((2, 0)))?;
        if lock {
            sql.push(conn.dialect().for_update());
        }
        let mut rows = sql.fetch_all(conn).await?;
        if rows.len() > 1 {
            return Err(Error::MultipleObjects);
        }
        M::decode(&Row(rows.pop().ok_or(Error::NotFound)?))
    }

    pub(crate) async fn first_on(&self, conn: &mut Conn) -> Result<Option<M>> {
        self.rows(conn.dialect(), &[], None, Some((1, 0)))?
            .fetch_optional(conn)
            .await?
            .map(|row| M::decode(&Row(row)))
            .transpose()
    }

    pub(super) fn all_sql(&self, dialect: Dialect, bounds: Bounds) -> Result<Sql> {
        let mut sql = self.rows(dialect, &[], None, None)?;
        bounds.apply(&mut sql, dialect);
        Ok(sql)
    }

    pub(crate) async fn all_on(&self, conn: &mut Conn) -> Result<Vec<M>> {
        self.read_all(conn, Bounds::default()).await
    }

    pub(super) async fn read_all(&self, conn: &mut Conn, bounds: Bounds) -> Result<Vec<M>> {
        self.all_sql(conn.dialect(), bounds)?
            .collect_rows(conn, |row| M::decode(&Row(row)))
            .await
    }

    pub(crate) async fn page_on(&self, conn: &mut Conn, number: u32, size: u32) -> Result<Page<M>> {
        self.read_page(conn, number, size, &[], M::decode).await
    }

    pub(crate) async fn page_with(
        &self,
        conn: &mut Conn,
        window: ListWindow,
        joins: &[(&Field, &str)],
    ) -> Result<Page<Joined<M>>> {
        let sql = self.rows(conn.dialect(), joins, None, Some(window.fetch))?;
        decode_page(
            sql.fetch_all(conn).await?,
            window.number,
            window.size,
            |row| decode_join(row, joins),
        )
    }

    // A field that is readable for this actor can still be suppressed by
    // a particular row. Rust policy functions cannot be translated to SQL.
    // Keep SQL predicates and ordering, but apply visibility to the actual
    // rows before computing a page or its lookahead.
    // Carry the decision (e.g. a field mask or an approved caption) only
    // for returned rows. Neither the skipped prefix nor lookahead is retained.
    pub(crate) async fn permitted_page<A>(
        &self,
        conn: &mut Conn,
        window: ListWindow,
        joins: &[(&Field, &str)],
        admit: impl Fn(&M) -> Option<A>,
    ) -> Result<Page<(Joined<M>, A)>> {
        let mut items = Vec::new();
        let has_next = self
            .permitted_window(conn, window.fetch, joins, admit, |row, decision| {
                if items.len() < window.size as usize {
                    items.push((row, decision));
                }
            })
            .await?;
        Ok(Page {
            items,
            page: window.number,
            has_next: has_next && window.fetch.0 > i64::from(window.size),
        })
    }

    pub(crate) async fn permitted_first<A>(
        &self,
        conn: &mut Conn,
        joins: &[(&Field, &str)],
        admit: impl Fn(&M) -> Option<A>,
    ) -> Result<Option<(Joined<M>, A)>> {
        let mut first = None;
        self.permitted_window(conn, (1, 0), joins, admit, |row, decision| {
            first = Some((row, decision));
        })
        .await?;
        Ok(first)
    }

    pub(crate) async fn permitted_exists(
        &self,
        conn: &mut Conn,
        allows: impl Fn(&M) -> bool,
    ) -> Result<bool> {
        self.permitted_window(
            conn,
            (1, 0),
            &[],
            |row| allows(row).then_some(()),
            |_, _| {},
        )
        .await
    }

    // A page asks for one additional visible match as lookahead. first and
    // exists stop at the first permitted row. Each caller chooses what to
    // retain, while ordering, policy decisions and scan bounds stay shared.
    async fn permitted_window<A>(
        &self,
        conn: &mut Conn,
        (width, mut skip): (i64, i64),
        joins: &[(&Field, &str)],
        admit: impl Fn(&M) -> Option<A>,
        mut collect: impl FnMut(Joined<M>, A),
    ) -> Result<bool> {
        let mut needed = width;
        let mut offset = 0i64;
        let mut remaining = width.saturating_add(skip);
        let mut take = remaining;
        // Include any previous pages in the first window. When rows are
        // hidden, read additional windows rather than materializing all
        // matches or exposing the raw row count as the next-page marker.
        loop {
            let sql = self.rows(conn.dialect(), joins, None, Some((take, offset)))?;
            let count = sql
                .stream(
                    conn,
                    |raw| decode_join::<M>(&Row(raw), joins),
                    |item| {
                        if needed > 0
                            && let Some(decision) = admit(&item.0)
                        {
                            if skip > 0 {
                                skip -= 1;
                            } else {
                                needed -= 1;
                                collect(item, decision);
                            }
                        }
                        std::future::ready(Ok(()))
                    },
                )
                .await?;
            if needed == 0 || count < take as u64 {
                break;
            }
            offset = offset.checked_add(take).ok_or(Error::Invalid("page"))?;
            // Use only the last window's yield to size the next one.
            // A run of hidden rows must still grow the window even if
            // earlier pages were full. Never infer visibility from the rate.
            let prior = remaining;
            remaining = needed.saturating_add(skip);
            let admitted = prior - remaining;
            let upper = take.saturating_mul(2);
            take = if admitted == 0 {
                upper
            } else {
                let estimate = (remaining as u128 * take as u128).div_ceil(admitted as u128);
                estimate.clamp(width as u128, upper as u128) as i64
            };
        }
        Ok(needed == 0)
    }

    pub(crate) async fn permitted_count(
        &self,
        conn: &mut Conn,
        allows: impl Fn(&M) -> bool,
    ) -> Result<i64> {
        let mut count = 0i64;
        self.inspect_rows(conn, |row| {
            if allows(&row) {
                count += 1;
            }
        })
        .await?;
        Ok(count)
    }

    // Counts and parent visibility checks do not require display order.
    // Keep one complete row for a Rust callback, even for wide models.
    pub(crate) async fn inspect_rows(
        &self,
        conn: &mut Conn,
        mut inspect: impl FnMut(M),
    ) -> Result<()> {
        self.row_selection(conn.dialect(), M::FIELDS.iter(), &[], None)?
            .stream(
                conn,
                |row| M::decode(&Row(row)),
                |row| {
                    inspect(row);
                    std::future::ready(Ok(()))
                },
            )
            .await?;
        Ok(())
    }

    pub(super) fn page_sql(
        &self,
        dialect: Dialect,
        number: u32,
        size: u32,
        joins: &[(&Field, &str)],
    ) -> Result<Sql> {
        self.rows(dialect, joins, None, Some(paging(number, size)?))
    }

    async fn read_page<T>(
        &self,
        conn: &mut Conn,
        number: u32,
        size: u32,
        joins: &[(&Field, &str)],
        decode: impl Fn(&Row) -> Result<T>,
    ) -> Result<Page<T>> {
        let sql = self.page_sql(conn.dialect(), number, size, joins)?;
        decode_page(sql.fetch_all(conn).await?, number, size, decode)
    }

    fn mutation(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        id: M::Id,
        expected: Option<Revision>,
    ) -> Result<()> {
        self.write_predicates(sql, dialect)?;
        sql.push(" AND q0.id = ");
        bind_key(sql, id.object_id(), dialect, M::field("id")?.native);
        match (
            M::FIELDS.iter().find(|f| f.kind == Kind::Revision),
            expected,
        ) {
            (Some(version), Some(rev)) => {
                sql.push(" AND q0.")
                    .push(ident(version.column))
                    .push(" = ")
                    .push_bind(rev.get());
            }
            (None, None) => (),
            _ => return Err(Error::Invalid("version")),
        }
        Ok(())
    }

    async fn missing<T>(
        &self,
        conn: &mut Conn,
        id: M::Id,
        expected: Option<Revision>,
    ) -> Result<T> {
        if let Some(rev) = expected {
            let current = self.get_for_update(conn, id).await?;
            if current.revision() != Some(rev) {
                return Err(Error::StaleVersion);
            }
        }
        Err(Error::NotFound)
    }

    pub(crate) async fn update_on(
        &self,
        conn: &mut Conn,
        id: M::Id,
        expected: Option<Revision>,
        values: Vec<Assignment<M>>,
    ) -> Result<M> {
        let mut sql = db::query("UPDATE ");
        sql.push(ident(M::TABLE)).push(" AS q0 SET ");
        let wrote = change::assignments(&mut sql, conn.dialect(), &values)?;
        if let Some(v) = M::FIELDS.iter().find(|f| f.kind == Kind::Revision) {
            if expected.is_some_and(|r| r.get() == Revision::MAX) {
                return Err(Error::Invalid("version"));
            }
            let column = ident(v.column);
            if wrote {
                sql.push(", ");
            }
            sql.push(format!("{column} = {column} + 1"));
        }
        self.mutation(&mut sql, conn.dialect(), id, expected)?;
        if conn.dialect() == Dialect::MySql {
            // CLIENT_FOUND_ROWS counts a matched unversioned row even if
            // all assigned values were already equal.
            return match sql.execute(&mut *conn).await?.rows_affected() {
                0 => self.missing(conn, id, expected).await,
                1 => read_written::<M>(conn, id, self.source.organization).await,
                _ => Err(Error::Storage),
            };
        }
        returning::<M>(&mut sql, conn.dialect());
        match sql.fetch_optional(&mut *conn).await? {
            Some(row) => M::decode(&Row(row)),
            None => self.missing(conn, id, expected).await,
        }
    }

    pub(crate) async fn delete_on(
        &self,
        conn: &mut Conn,
        id: M::Id,
        expected: Option<Revision>,
    ) -> Result<()> {
        let mut sql = db::query("DELETE FROM ");
        sql.push(ident(M::TABLE)).push(" AS q0");
        self.mutation(&mut sql, conn.dialect(), id, expected)?;
        match sql.execute(&mut *conn).await?.rows_affected() {
            0 => self.missing(conn, id, expected).await,
            1 => Ok(()),
            _ => Err(Error::Storage),
        }
    }
}

fn decode_join<M: Model>(row: &Row, joins: &[(&Field, &str)]) -> Result<Joined<M>> {
    let model = M::decode(row)?;
    Ok((model, decode_relations(row, M::FIELDS.len(), joins)?))
}

fn decode_relations(
    row: &Row,
    width: usize,
    joins: &[(&Field, &str)],
) -> Result<BTreeMap<&'static str, String>> {
    let mut values = BTreeMap::new();
    for (offset, &(field, projection)) in joins.iter().enumerate() {
        let index = width + offset;
        if field.nullable && row.0.is_null(index)? {
            if !row.0.is_null(field.column)? {
                return Err(Error::Storage);
            }
            continue;
        }
        let value = match (projection, field.kind) {
            ("id", Kind::Ref) => row.0.try_get::<i64>(index)?.to_string(),
            ("id", Kind::UuidRef) => row
                .0
                .try_get::<String>(index)?
                .parse::<UuidKey<()>>()
                .map_err(|_| Error::Storage)?
                .to_string(),
            _ => row.0.try_get::<String>(index)?,
        };
        if values.insert(field.name, value).is_some() {
            return Err(Error::Invalid("duplicate relation"));
        }
    }
    Ok(values)
}
