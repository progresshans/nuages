use super::{
    CursorKey, CursorPage, Filter, HasColumns, JoinedQuery, Model, Order, OrderTerms, Page,
    Projected, ProjectionWindow, QuerySet, Result, Selected, Selection, Transaction,
};
use std::marker::PhantomData;

/// Internal type selector for `projection!`. A slot is local to its generated
/// column set. It is never stored, used as a database ordinal or sent over HTTP.
#[doc(hidden)]
pub trait ProjectionSlot<const SLOT: usize> {
    type Value;
}

// Keep normalization of the inferred default separate from the slot
// equality on the struct. A direct default makes rustc 1.100.1 recurse
// while checking FromQuery's opaque future for that struct.
#[doc(hidden)]
pub trait ProjectionDefault {
    type Value;
}

impl<T> ProjectionDefault for T {
    type Value = T;
}

/// A typed read result. Use `projection!` to infer the Rust types of selected
/// columns. The macro uses the model's column set, including nullable and
/// custom field types. Aliasing a field only changes its result name.
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// struct Item { id: Key<Self>, name: String, note: Option<String> }
/// projection!(Card for Item { id, name as title, note });
/// # async fn example(tx: &mut Transaction) -> Result<()> {
/// let cards = Item::query().page_as::<Card>(tx, 1, 20).await?;
/// let titles = cards.map(|card| card.title);
/// # Ok(())
/// # }
/// ```
///
/// A struct literal cannot change an inferred field's type.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// struct Item { id: Key<Self>, title: String }
/// projection!(Card for Item { title });
/// let _ = Card { title: false };
/// ```
///
/// Opt into reusing the same readable fields on a resource and in the
/// admin. Field order does not grant a caller access to an input.
///
/// ```
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// #[schema(fields(id, name, note))]
/// struct Item { id: Key<Self>, name: String, note: Option<String> }
/// projection! {
///     #[projection(read)]
///     Card for Item { name, note }
/// }
/// let _admin = Admin::<Item>::at("/admin/items/")
///     .columns::<Card>()
///     .add_fields(|fields| fields.field_order(Card::columns()));
/// assert_eq!(Card::FIELDS, ["name", "note"]);
/// ```
///
/// A resource read schema keeps the model's original field names. A custom
/// response using only `#[projection(dto)]` can rename readable scalar fields
/// and use `#[from_query(display)]` to publish their display text as strings.
/// Use `#[projection(wire = MyTextSchema)]` with a displayed DTO column
/// to describe its string format. The application owns this conversion.
/// A DTO can also include a nested result whose type implements Serialize
/// and JsonSchema, including Option and Vec. A resource read declaration
/// stays flat; bind nested policies on the actual resource.
/// Neither option can expose a raw foreign key.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// #[schema(fields(id, name))]
/// struct Item { id: Key<Self>, name: String }
/// projection!(#[projection(read)] Card for Item { name as title });
/// ```
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// #[schema(fields(id, owner(fields(username))))]
/// struct Item {
///     id: Key<Self>,
///     #[column(on_delete = Restrict)]
///     owner: Ref<User>,
/// }
/// projection!(#[projection(read)] Card for Item { owner });
/// ```
///
/// A private column has no inferred result slot.
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// struct Item { id: Key<Self>, #[column(private)] note: String }
/// projection!(Card for Item { id, note as label });
/// ```
///
/// For exact type annotations, derive on a named struct and select a source with
/// `#[from_query(Product)]`. Fields use the same names and Rust types as
/// the model unless `column = other_name` or `display` is specified.
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// struct Item { id: Key<Self>, title: String, stock: i64 }
///
/// #[derive(FromQuery)]
/// #[from_query(Item)]
/// struct Card {
///     #[from_query(column = title)]
///     name: String,
///     #[from_query(display)]
///     stock: String,
/// }
/// # async fn example(tx: &mut Transaction) -> Result<()> {
/// let cards = Item::filter(|i| i.stock.gt(0)).page_as::<Card>(tx, 1, 20).await?;
/// # Ok(())
/// # }
/// ```
///
/// A single-source child lets `projection!` infer its target model. A
/// to-one child can itself join further to-one views. Each collection is
/// fetched in batches after choosing the parent rows. Use `via` for a
/// child's reference to its parent and `through Product::TAGS` for a
/// declared many-to-many relation.
///
/// ```
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Category", table = "category")]
/// struct Category { id: Key<Self>, name: String }
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// struct Item {
///     id: Key<Self>, title: String,
///     #[column(on_delete = Restrict)] category: Option<Ref<Category>>,
/// }
/// projection!(Label for Category { name });
/// projection!(Card for Item { title, category: Option<Label> });
/// projection!(Shelf for Category { name, items: Vec<Card> via category });
/// let shelves = Shelf::query();
/// ```
///
/// A bare child requires a non-nullable reference. A missing or filtered
/// target then returns [crate::Error::NotFound]. Use `Option<Label>` to
/// keep that parent with a missing child. A nullable reference always
/// requires `Option`.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Folder", table = "folder")]
/// struct Folder {
///     id: Key<Self>, name: String,
///     #[column(on_delete = Restrict)] parent: Option<Ref<Self>>,
/// }
/// projection!(Label for Folder { name });
/// projection!(Card for Folder { name, parent: Label });
/// ```
///
/// With `#[derive(FromQuery)]`, mark a field `#[from_query(one)]` or
/// `#[from_query(many, via = item)]`. For a shared child result, specify
/// the target explicitly with `#[from_query(one = Category)]`,
/// `#[from_query(many = Tag, through(ProductTag, product, tag))]` or
/// `#[from_query(many = Comment, via = item)]`. A collection child can
/// include local columns and nested to-one joins. Batch
/// additional collections separately. Pass a query factory with
/// `query = visible_tags` and optionally `links = active_links` to retain
/// explicit filters and order. Each factory returns a typed [QuerySet].
///
/// Use [crate::ReadScope::select] on a mounted resource with a scalar-only
/// result. Each read checks resource and actor visibility.
///
/// A result struct cannot silently decode a different Rust type.
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "store_item")]
/// struct Item { id: Key<Self>, stock: i64 }
/// #[derive(FromQuery)]
/// #[from_query(Item)]
/// struct Card { stock: bool }
/// ```
pub trait FromQuery<M: Model>: Send + Sized + 'static {
    /// Check additional storage dependencies even when a parent-only
    /// operation does not materialize the result.
    #[doc(hidden)]
    fn __validate(query: &super::QuerySet<M>, tx: &mut Transaction) -> Result<()>;

    #[doc(hidden)]
    fn __page(
        query: &QuerySet<M>,
        tx: &mut Transaction,
        window: ProjectionWindow,
        require_one: bool,
    ) -> impl Future<Output = Result<Page<Self>>> + Send;
}

/// A single-source result can start a read just like its model. Both
/// `projection!` and `#[derive(FromQuery)]` implement this trait. Filters and
/// ordering use the model's columns, including those omitted from the result.
/// All reads use the same storage checks as `Model::select::<View>()`. For a
/// mounted resource, call [crate::ReadScope::select] on the authorized scope.
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// struct Item { id: Key<Self>, title: String, stock: i64 }
/// projection!(Card for Item { title });
/// # async fn example(id: Key<Item>) -> Result<()> {
/// let item = Card::get(id).await?;
/// let cards = Card::filter(|i| i.stock.gt(0)).order_by(|i| i.title.asc()).all().await?;
/// # Ok(())
/// # }
/// ```
///
/// A result shared by several models needs an explicit source.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// struct Item { id: Key<Self>, title: String }
/// #[derive(Model)]
/// #[model(name = "store.Book", table = "book")]
/// struct Book { id: Key<Self>, title: String }
/// #[derive(FromQuery)]
/// #[from_query(Item, Book)]
/// struct Card { title: String }
/// let items = Item::select::<Card>();
/// let _ = Card::query();
/// ```
///
/// Views have no write methods.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "store.Item", table = "item")]
/// struct Item { id: Key<Self>, title: String }
/// projection!(Card for Item { title });
/// let _ = Card::create([Item::TITLE.set("new".into())]);
/// ```
pub trait QueryView<M: Model>: FromQuery<M> {
    fn query() -> Selected<M, Self> {
        M::select()
    }

    fn filter<P: Into<Filter<M>>>(predicate: impl FnOnce(&M::Filters) -> P) -> Selected<M, Self>
    where
        M: HasColumns,
    {
        M::filter(predicate).select()
    }

    fn exclude<P: Into<Filter<M>>>(predicate: impl FnOnce(&M::Filters) -> P) -> Selected<M, Self>
    where
        M: HasColumns,
    {
        M::exclude(predicate).select()
    }

    /// Refine using an existing typed product of column comparisons.
    fn filter_expr(condition: impl Into<Filter<M>>) -> Selected<M, Self> {
        M::filter_expr(condition).select()
    }
    fn exclude_expr(condition: impl Into<Filter<M>>) -> Selected<M, Self> {
        M::exclude_expr(condition).select()
    }

    fn order_by<K>(keys: impl FnOnce(&<M as HasColumns>::Filters) -> K) -> Selected<M, Self>
    where
        M: HasColumns,
        K: OrderTerms<Order<M>>,
    {
        M::order_by(keys).select()
    }
    fn order_by_expr(order: impl OrderTerms<Order<M>>) -> Selected<M, Self> {
        M::order_by_expr(order).select()
    }

    super::selectors::direct_reads!(M => Selected<M, Self>);

    /// Read one named result, or a positional batch with the same relations.
    fn get<K: super::lookup::Keys<M>>(
        keys: K,
    ) -> impl Future<Output = Result<super::lookup::Rows<M, K, Self>>> + Send
    where
        K::Shape: super::lookup::Project<M, Self>,
    {
        async move { Self::query().get(keys).await }
    }

    /// Fetch views in input order, preserving duplicates and gaps.
    fn get_many(ids: &[M::Id]) -> impl Future<Output = Result<Vec<Option<Self>>>> + Send
    where
        Self: KeyedProjection<M>,
    {
        async move { Self::query().get_many(ids).await }
    }

    /// Continue a scalar view from a signed position and a requested size.
    fn cursor_page(
        key: &CursorKey,
        page: (Option<&str>, u32),
    ) -> impl Future<Output = Result<CursorPage<Self>>> + Send
    where
        Self: FlatProjection<M>,
    {
        async move { Self::query().cursor_page(key, page).await }
    }
}

impl<M: Model> QuerySet<M> {
    /// Read exactly the named projection's columns and relations. Parent
    /// filters and ordering are retained. Use a snapshot for consistency
    /// across a parent page and its batched collections. Like [Self::project],
    /// this requires direct storage access for every participating model.
    pub async fn page_as<V: FromQuery<M>>(
        &self,
        tx: &mut Transaction,
        number: u32,
        size: u32,
    ) -> Result<Page<V>> {
        V::__page(self, tx, ProjectionWindow::page(number, size), false).await
    }
}

/// Reserve a range of SQL aliases for a named projection, starting at its
/// own parent. Only the eager loader may assign the initial alias.
#[doc(hidden)]
pub struct ProjectionRoot<'q, M> {
    pub(crate) query: &'q QuerySet<M>,
    pub(crate) level: usize,
}

impl<'q, M: Model> ProjectionRoot<'q, M> {
    /// Infer a shorthand relation's model from its single-source view.
    /// A target factory must return a query over that very same model.
    pub fn source<V: QueryView<M>>(query: QuerySet<M>) -> (QuerySet<M>, &'static M::Columns)
    where
        M: HasColumns,
    {
        (query, M::cols())
    }

    pub fn project<S: Selection<M>>(self, columns: S) -> Result<JoinedQuery<'q, M, S::Output>> {
        JoinedQuery::at(self.query.project(columns), self.level)
    }
}

/// Generated for named child rows whose references can be resolved in
/// one SELECT. Collections are batched separately.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be read as one child row of `{M}`",
    note = "select scalar fields and to-one references; batch further collections separately"
)]
pub trait BatchResult<M: Model>: FromQuery<M> {
    /// Hand-written results may have checks outside their SQL plan. The
    /// derive expresses every dependency in the joined plan itself.
    fn __check_input(query: &super::QuerySet<M>, tx: &mut Transaction) -> Result<()> {
        Self::__validate(query, tx)
    }

    fn __joined(query: &QuerySet<M>) -> Result<JoinedQuery<'_, M, Self>> {
        Self::__plan(ProjectionRoot { query, level: 0 })
    }

    fn __plan(root: ProjectionRoot<'_, M>) -> Result<JoinedQuery<'_, M, Self>>;
}

/// Derived storage views and typed load plans can decode a requested set
/// without repeating the query for each key or requiring Clone on the result.
#[doc(hidden)]
pub trait KeyedProjection<M: Model>: FromQuery<M> {
    fn __by_keys(
        query: &QuerySet<M>,
        tx: &mut Transaction,
        ids: &[M::Id],
    ) -> impl Future<Output = Result<Vec<Option<Self>>>> + Send;
}

// A relation target contributes a sealed selection and a pure conversion.
// Its storage types stay inferred even when the output uses display text.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a scalar projection of `{M}`",
    note = "derive FromQuery for this model using only local columns"
)]
pub trait FlatProjection<M: Model>: KeyedProjection<M> {
    fn __fields() -> ProjectionFields<M, Self, impl Selection<M>>;

    #[doc(hidden)]
    fn __flat_keys(
        query: &QuerySet<M>,
        tx: &mut Transaction,
        ids: &[M::Id],
    ) -> impl Future<Output = Result<Vec<Option<Self>>>> + Send {
        async move {
            let query = tx.prepare(query)?;
            let fields = Self::__fields();
            query
                .project(fields.columns)
                .get_many_on(tx.connection_mut(), ids, false, fields.build)
                .await
        }
    }
}

#[doc(hidden)]
pub struct ProjectionFields<M: Model, V, S: Selection<M>> {
    pub columns: S,
    pub build: fn(<S as Projected<M>>::Output) -> V,
    marker: PhantomData<fn() -> M>,
}

impl<M: Model, V, S: Selection<M>> ProjectionFields<M, V, S> {
    pub fn new(columns: S, build: fn(S::Output) -> V) -> Self {
        Self {
            columns,
            build,
            marker: PhantomData,
        }
    }
}
