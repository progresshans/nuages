//! A page joins only to-one relations. Collections are attached after the
//! parent slice has been chosen and before the caller releases the transaction.
use super::super::{Expr, paths::JoinAliases};
use super::{
    BatchProjection, Column, Field, Model, Page, Projection, QuerySet, Relation, Row, Selection,
    SortDirection, Sql, Store, Transaction, db, ident, page, reference, registered, select,
    selected,
};
use crate::{
    Error, Result,
    data::{BatchResult, ProjectionRoot, ProjectionWindow, RecordKey},
};
use std::collections::HashMap;

type AddJoin = dyn Fn(&mut Transaction, &mut Sql) -> Result<()> + Send + Sync;
type Read<T> = dyn Fn(&Row) -> Result<T> + Send + Sync;

pub(super) enum JoinVia {
    Forward(&'static Field),
    Reverse(&'static Field),
}

/// A typed projection with to-one joins. The plan borrows its root query
/// and retains each target's conditions, never a database connection.
pub struct JoinedQuery<'q, M, V> {
    pub(super) source: &'q QuerySet<M>,
    columns: Vec<super::SelectedFields>,
    joins: Vec<Box<AddJoin>>,
    pub(super) aliases: JoinAliases,
    pub(super) order: Vec<(usize, &'static Field, SortDirection)>,
    pub(super) decode: Box<Read<V>>,
}

// A prepared batch owns its child query. Keep the joined projection
// separately so it can borrow that query only during execution.
pub(super) struct JoinedParts<M, V> {
    model: std::marker::PhantomData<fn() -> M>,
    columns: Vec<super::SelectedFields>,
    joins: Vec<Box<AddJoin>>,
    aliases: JoinAliases,
    order: Vec<(usize, &'static Field, SortDirection)>,
    decode: Box<Read<V>>,
}

impl<M, V> JoinedQuery<'_, M, V> {
    pub(super) fn into_parts(self) -> JoinedParts<M, V> {
        JoinedParts {
            model: std::marker::PhantomData,
            columns: self.columns,
            joins: self.joins,
            aliases: self.aliases,
            order: self.order,
            decode: self.decode,
        }
    }
}

impl<M, V> JoinedParts<M, V> {
    pub(super) fn bind(self, source: &crate::data::QuerySet<M>) -> JoinedQuery<'_, M, V> {
        JoinedQuery {
            source,
            columns: self.columns,
            joins: self.joins,
            aliases: self.aliases,
            order: self.order,
            decode: self.decode,
        }
    }
}

impl<'q, M: Model, S: Selection<M>> Projection<'q, M, S> {
    #[doc(hidden)]
    pub fn __joined(self) -> Result<JoinedQuery<'q, M, S::Output>> {
        JoinedQuery::new(self)
    }

    /// Select one optional target per source. Chain for multiple references
    /// on the same model. Target filters belong to ON, not the parent WHERE.
    pub fn select_related<T: Model, U: Selection<T>>(
        self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        targets: Projection<'_, T, U>,
    ) -> Result<JoinedQuery<'q, M, (S::Output, Option<U::Output>)>> {
        JoinedQuery::new(self)?.select_related(via, targets)
    }

    /// Select at most one child with a unique foreign key back to the parent.
    pub fn select_reverse<T: Model, U: Selection<T>>(
        self,
        via: Column<T, impl Relation<M> + Store + 'static>,
        targets: Projection<'_, T, U>,
    ) -> Result<JoinedQuery<'q, M, (S::Output, Option<U::Output>)>> {
        JoinedQuery::new(self)?.select_reverse(via, targets)
    }

    /// Materialize a parent page together with its keys for subsequent
    /// collection reads. Use an explicit snapshot for cross-query consistency.
    pub async fn load_page<'t>(
        self,
        tx: &'t mut Transaction,
        number: u32,
        size: u32,
    ) -> Result<RelatedPage<'t, 'q, M, S::Output>> {
        self.__load_window(tx, ProjectionWindow::page(number, size))
            .await
    }

    #[doc(hidden)]
    pub async fn __load_window<'t>(
        self,
        tx: &'t mut Transaction,
        window: ProjectionWindow,
    ) -> Result<RelatedPage<'t, 'q, M, S::Output>> {
        let key = Column::<M, M::Id>::__new(M::field("id")?);
        let rows = self
            .query
            .project((key, self.selection))
            .__window(tx, window)
            .await?;
        Ok(RelatedPage::new(tx, self.query, rows))
    }
}

impl<'q, M: Model, V: Send + 'static> JoinedQuery<'q, M, V> {
    pub(super) fn new<S: Selection<M, Output = V>>(source: Projection<'q, M, S>) -> Result<Self> {
        Self::at(source, 0)
    }

    pub(crate) fn at<S: Selection<M, Output = V>>(
        source: Projection<'q, M, S>,
        level: usize,
    ) -> Result<Self> {
        let fields = if level == 0 {
            select::<M, S>(source.selection, level, "p")
        } else {
            select::<M, S>(source.selection, level, &format!("r{level}_"))
        }?;
        Ok(Self::from_fields(source.query, fields))
    }

    pub(super) fn from_fields(source: &'q QuerySet<M>, fields: super::Selected<V>) -> Self {
        Self {
            source,
            columns: vec![fields.fields.clone()],
            joins: vec![],
            aliases: JoinAliases::default(),
            order: vec![],
            decode: Box::new(move |row| fields.read(row)),
        }
    }

    /// Add a to-one projection. Explicit target order terms are applied
    /// first, in join order, followed by source ordering and the source key.
    pub fn select_related<T: Model, U: Selection<T>>(
        self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        targets: Projection<'_, T, U>,
    ) -> Result<JoinedQuery<'q, M, (V, Option<U::Output>)>> {
        self.forward(via, targets, true)
    }

    pub(super) fn forward<T: Model, U: Selection<T>>(
        self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        targets: Projection<'_, T, U>,
        ordered: bool,
    ) -> Result<JoinedQuery<'q, M, (V, Option<U::Output>)>> {
        let field = reference::<M, T>(via)?;
        let plan = JoinedQuery::at(targets, self.next_alias())?;
        self.join(plan, JoinVia::Forward(field), ordered, Ok)
    }

    /// The target can contribute further to-one joins. Its filters are
    /// attached to its own LEFT JOIN even when its parent is optional.
    #[doc(hidden)]
    pub fn __optional<T: Model, W: BatchResult<T>>(
        self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        query: &QuerySet<T>,
    ) -> Result<JoinedQuery<'q, M, (V, Option<W>)>> {
        let field = reference::<M, T>(via)?;
        let plan = W::__plan(ProjectionRoot {
            query,
            level: self.next_alias(),
        })?;
        self.join(plan, JoinVia::Forward(field), true, Ok)
    }

    /// Only a required FK may produce a bare result. A target filtered
    /// out of its own scope fails the read without dropping the parent.
    #[doc(hidden)]
    pub fn __required<T: Model, W: BatchResult<T>>(
        self,
        via: Column<M, <T::Id as RecordKey<T>>::Reference>,
        query: &QuerySet<T>,
    ) -> Result<JoinedQuery<'q, M, (V, W)>> {
        let field = reference::<M, T>(via)?;
        let plan = W::__plan(ProjectionRoot {
            query,
            level: self.next_alias(),
        })?;
        self.join(plan, JoinVia::Forward(field), true, |row| {
            row.ok_or(Error::NotFound)
        })
    }

    /// Add the inverse of a one-to-one relation. An organization key can
    /// participate in the uniqueness constraint when its scope is mandatory.
    pub fn select_reverse<T: Model, U: Selection<T>>(
        self,
        via: Column<T, impl Relation<M> + Store + 'static>,
        targets: Projection<'_, T, U>,
    ) -> Result<JoinedQuery<'q, M, (V, Option<U::Output>)>> {
        let field = reference::<T, M>(via)?;
        if !field.unique
            && !T::UNIQUE.iter().any(|key| {
                key.contains(&field.name)
                    && key.iter().all(|c| *c == field.name || Some(*c) == T::SCOPE)
            })
        {
            return Err(Error::Invalid("reverse join requires a unique reference"));
        }
        let plan = JoinedQuery::at(targets, self.next_alias())?;
        self.join(plan, JoinVia::Reverse(field), true, Ok)
    }

    pub(super) fn join<T: Model, W: Send + 'static, R: Send + 'static>(
        mut self,
        targets: JoinedQuery<'_, T, W>,
        via: JoinVia,
        ordered: bool,
        resolve: fn(Option<W>) -> Result<R>,
    ) -> Result<JoinedQuery<'q, M, (V, R)>> {
        let parent = self.columns[0].level;
        let level = self.next_alias();
        if targets.columns[0].level != level {
            return Err(Error::Invalid("relation projection alias"));
        }
        let on = match via {
            JoinVia::Forward(field) => {
                // A filtered join may intentionally hide a target from
                // this view. It cannot supply the direct path's order key.
                let source = &targets.source.source;
                if source.filters.is_empty()
                    && matches!(&*source.scope.0, Expr::Constant(true))
                    && source.organization.is_none()
                {
                    self.aliases.add::<T>(parent, level, field);
                }
                format!("q{level}.id = q{parent}.{}", ident(field.column))
            }
            JoinVia::Reverse(field) => format!("q{level}.{} = q{parent}.id", ident(field.column)),
        };
        let query = QuerySet::clone(targets.source);
        if ordered {
            for term in &query.source.order {
                let field = registered::<T>(term.local_field()?)?;
                if !T::COLUMNS.contains(&field.column) {
                    return Err(Error::Forbidden);
                }
                self.order.push((level, field, term.direction()));
                if field.kind.is_key() {
                    break;
                }
            }
        }
        let present = format!("$present{level}");
        self.columns.extend(targets.columns);
        self.joins.push(Box::new(move |tx, sql| {
            // A named target may supply its own filtered nested reference.
            // Its predicate still cannot observe a hidden column.
            query.validate_child()?;
            let target = tx.prepare(&query)?;
            sql.push(format!(
                " LEFT JOIN {} AS q{level} ON {on} AND ",
                ident(T::TABLE)
            ));
            target.conditions(sql, tx.connection_mut().dialect(), level)
        }));
        self.joins.extend(targets.joins);
        self.aliases.extend(targets.aliases);
        self.order.extend(targets.order);
        Ok(JoinedQuery {
            source: self.source,
            columns: self.columns,
            joins: self.joins,
            aliases: self.aliases,
            order: self.order,
            decode: Box::new(move |row| {
                let matched = row.0.try_get::<bool>(present.as_str())?;
                Ok((
                    (self.decode)(row)?,
                    resolve(matched.then(|| (targets.decode)(row)).transpose()?)?,
                ))
            }),
        })
    }

    #[doc(hidden)]
    pub fn __map<T: Send + 'static>(
        self,
        build: impl Fn(V) -> T + Send + Sync + 'static,
    ) -> JoinedQuery<'q, M, T> {
        JoinedQuery {
            source: self.source,
            columns: self.columns,
            joins: self.joins,
            aliases: self.aliases,
            order: self.order,
            decode: Box::new(move |row| Ok(build((self.decode)(row)?))),
        }
    }

    pub(super) fn next_alias(&self) -> usize {
        // A subtree starts at its parent's next free slot and occupies one
        // alias per column group, including the subtree root.
        self.columns[0].level + self.columns.len()
    }

    pub(super) fn select_sql(&self, tx: &mut Transaction, key: &str) -> Result<Sql> {
        let mut sql = db::query(format!("SELECT {key}"));
        self.write_selection(tx, &mut sql)?;
        Ok(sql)
    }

    pub(super) fn write_selection(&self, tx: &mut Transaction, sql: &mut Sql) -> Result<()> {
        let dialect = tx.connection_mut().dialect();
        for fields in &self.columns {
            if fields.level > 0 {
                sql.push(", ");
            }
            sql.push(fields.sql(dialect));
            if fields.level > 0 {
                let level = fields.level;
                sql.push(format!(
                    ", q{level}.id IS NOT NULL AS {}",
                    ident(&format!("$present{level}"))
                ));
            }
        }
        sql.push(format!(" FROM {} AS q0", ident(M::TABLE)));
        for join in &self.joins {
            join(tx, sql)?;
        }
        Ok(())
    }

    async fn read<R: Send>(
        &self,
        tx: &mut Transaction,
        window: ProjectionWindow,
        key: &str,
        decode: impl Fn(&Row) -> Result<R> + Send,
    ) -> Result<Page<R>> {
        let source = tx.prepare(self.source)?;
        let sql = self.select_sql(tx, key)?;
        page(tx, &source, sql, &self.order, &self.aliases, window, decode).await
    }

    /// Execute only the joined page, without loading collections.
    pub async fn page(&self, tx: &mut Transaction, number: u32, size: u32) -> Result<Page<V>> {
        self.__window(tx, ProjectionWindow::page(number, size))
            .await
    }

    #[doc(hidden)]
    pub async fn __window(
        &self,
        tx: &mut Transaction,
        window: ProjectionWindow,
    ) -> Result<Page<V>> {
        self.read(tx, window, "", &self.decode).await
    }

    /// Load a joined page and retain just the keys needed to batch any
    /// reverse or many-to-many relationships on this transaction.
    pub async fn load_page<'t>(
        &self,
        tx: &'t mut Transaction,
        number: u32,
        size: u32,
    ) -> Result<RelatedPage<'t, 'q, M, V>> {
        self.__load_window(tx, ProjectionWindow::page(number, size))
            .await
    }

    #[doc(hidden)]
    pub async fn __load_window<'t>(
        &self,
        tx: &'t mut Transaction,
        window: ProjectionWindow,
    ) -> Result<RelatedPage<'t, 'q, M, V>> {
        let key = selected(Column::<M, M::Id>::__new(M::field("id")?))?;
        let column = format!("q0.{} AS \"$parent\", ", ident(key.column));
        let rows = self
            .read(tx, window, &column, |row| {
                Ok((M::Id::read(row, "$parent")?, (self.decode)(row)?))
            })
            .await?;
        Ok(RelatedPage::new(tx, self.source, rows))
    }
}

/// An already selected parent page. Each prefetch adds one ordered collection
/// per parent while preserving its position and the original lookahead.
#[must_use]
pub struct RelatedPage<'t, 'q, M: Model, V> {
    tx: &'t mut Transaction,
    query: &'q QuerySet<M>,
    parents: KeyedPage<M, V>,
}

impl<'t, 'q, M: Model, V> RelatedPage<'t, 'q, M, V> {
    // A size-one parent query already includes the second matching row
    // as lookahead. Do not fetch collections for a rejected selection.
    #[doc(hidden)]
    pub fn __check_cardinality(self, require_one: bool) -> Result<Self> {
        if require_one && (self.parents.rows.has_next || self.parents.rows.items.len() > 1) {
            return Err(Error::MultipleObjects);
        }
        Ok(self)
    }

    pub(in crate::data::query) fn new(
        tx: &'t mut Transaction,
        query: &'q QuerySet<M>,
        rows: Page<(M::Id, V)>,
    ) -> Self {
        Self {
            tx,
            query,
            parents: KeyedPage::new(rows),
        }
    }

    fn assemble<T, U>(
        self,
        mut by_key: HashMap<M::Id, Vec<T>>,
        mut combine: impl FnMut(V, Vec<T>) -> Result<U>,
    ) -> Result<RelatedPage<'t, 'q, M, U>> {
        Ok(RelatedPage {
            tx: self.tx,
            query: self.query,
            parents: self
                .parents
                .try_map(|id, row| combine(row, by_key.remove(&id).unwrap_or_default()))?,
        })
    }

    /// Combine a loaded parent and its batch of children into an application
    /// row. The page retains its rank, order and lookahead. The callback
    /// never receives a hidden key used internally to group the children.
    pub async fn attach_children<C: Model, S: BatchProjection<C>, U>(
        self,
        via: Column<C, impl Relation<M> + Store + 'static>,
        children: S,
        combine: impl FnMut(V, Vec<S::Output>) -> Result<U>,
    ) -> Result<RelatedPage<'t, 'q, M, U>> {
        let rows = self
            .tx
            .prefetch(self.query, self.parents.keys(), via, children)
            .await?;
        self.assemble(rows, combine)
    }

    /// Attach children matching the supplied query. An empty relation is
    /// an empty vector even when other parents on the page have children.
    pub async fn prefetch<C: Model, S: BatchProjection<C>>(
        self,
        via: Column<C, impl Relation<M> + Store + 'static>,
        children: S,
    ) -> Result<RelatedPage<'t, 'q, M, (V, Vec<S::Output>)>> {
        self.attach_children(via, children, |row, children| Ok((row, children)))
            .await
    }

    /// Attach targets of the visible link rows. Link and target predicates,
    /// order, organization and parameter limits follow Transaction::prefetch_through.
    pub async fn prefetch_through<L: Model, C: Model, S: BatchProjection<C>>(
        self,
        links: &QuerySet<L>,
        from: Column<L, impl Relation<M> + Store + 'static>,
        to: Column<L, impl Relation<C> + Store + 'static>,
        targets: S,
    ) -> Result<RelatedPage<'t, 'q, M, (V, Vec<S::Output>)>> {
        let rows = self
            .tx
            .prefetch_through(self.query, self.parents.keys(), links, from, to, targets)
            .await?;
        self.assemble(rows, |row, children| Ok((row, children)))
    }

    pub fn into_page(self) -> Page<V> {
        self.parents.rows
    }
}

/// One ordered parent page with its typed keys retained for batched reads.
/// The page is detached from the connection. Pass child scopes from the same
/// snapshot when all of the reads must agree. It grants no access by itself.
#[must_use]
pub struct KeyedPage<M: Model, V> {
    keys: Vec<M::Id>,
    rows: Page<V>,
}

impl<M: Model, V> KeyedPage<M, V> {
    pub(crate) fn new(rows: Page<(M::Id, V)>) -> Self {
        let mut keys = Vec::with_capacity(rows.items.len());
        let rows = rows.map(|(key, item)| {
            keys.push(key);
            item
        });
        Self { keys, rows }
    }

    /// Only the IDs on this page, excluding the lookahead.
    pub fn keys(&self) -> &[M::Id] {
        &self.keys
    }

    /// Change each public item while retaining the same authorized keys,
    /// page number, order and lookahead for the next batch. A failed mapping
    /// returns an error instead of a partial page.
    pub fn try_map<U>(
        self,
        mut transform: impl FnMut(M::Id, V) -> Result<U>,
    ) -> Result<KeyedPage<M, U>> {
        let mut keys = self.keys.iter().copied();
        let rows = self.rows.try_map(|row| {
            let id = keys.next().ok_or(Error::Storage)?;
            transform(id, row)
        })?;
        Ok(KeyedPage {
            keys: self.keys,
            rows,
        })
    }

    /// Finish an assembled page when the caller no longer needs grouping
    /// keys. Only the application's row shape is returned.
    pub fn into_rows(self) -> Page<V> {
        self.rows
    }

    /// Finish the batch. Each public key remains paired with its own item.
    pub fn into_page(self) -> Page<(M::Id, V)> {
        Page {
            page: self.rows.page,
            has_next: self.rows.has_next,
            items: self.keys.into_iter().zip(self.rows.items).collect(),
        }
    }
}
