//! A page joins only to-one relations. Collections are attached after the
//! parent slice has been chosen and before the caller releases the transaction.
use super::{
    BatchProjection, Column, Field, Model, Page, Projection, Query, Relation, Row, Selection,
    SortDirection, Sql, Store, Transaction, db, ident, page, reference, registered, select,
    selected,
};
use crate::{Error, Result, data::ProjectionWindow};
use std::collections::HashMap;

type AddJoin = dyn Fn(&mut Transaction, &mut Sql) -> Result<()> + Send + Sync;
type Read<T> = dyn Fn(&Row) -> Result<T> + Send + Sync;

/// A typed projection with to-one joins. The plan borrows its root query
/// and retains each target's conditions, never a database connection.
pub struct JoinedQuery<'q, M, V> {
    pub(super) source: &'q Query<M>,
    columns: Vec<super::SelectedFields>,
    joins: Vec<Box<AddJoin>>,
    pub(super) order: Vec<(usize, &'static Field, SortDirection)>,
    pub(super) decode: Box<Read<V>>,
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
        let fields = select::<M, S>(source.selection, 0, "p")?;
        Ok(Self {
            source: source.query,
            columns: vec![fields.fields.clone()],
            joins: vec![],
            order: vec![],
            decode: Box::new(move |row| fields.read(row)),
        })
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
        let on = format!("q{}.id = q0.{}", self.joins.len() + 1, ident(field.column));
        self.join(targets, on, ordered)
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
        let on = format!("q{}.{} = q0.id", self.joins.len() + 1, ident(field.column));
        self.join(targets, on, true)
    }

    fn join<T: Model, U: Selection<T>>(
        mut self,
        targets: Projection<'_, T, U>,
        on: String,
        ordered: bool,
    ) -> Result<JoinedQuery<'q, M, (V, Option<U::Output>)>> {
        let level = self.joins.len() + 1;
        let query = Query::clone(targets.query);
        if ordered {
            for term in &query.source.order {
                let field = registered::<T>(term.field())?;
                if !T::COLUMNS.contains(&field.column) {
                    return Err(Error::Forbidden);
                }
                self.order.push((level, field, term.direction()));
                if field.kind.is_key() {
                    break;
                }
            }
        }
        let fields = select::<T, U>(targets.selection, level, &format!("r{level}_"))?;
        let present = format!("$present{level}");
        self.columns.push(fields.fields.clone());
        self.joins.push(Box::new(move |tx, sql| {
            let target = tx.prepare(&query)?;
            sql.push(format!(
                " LEFT JOIN {} AS q{level} ON {on} AND ",
                ident(T::TABLE)
            ));
            target.conditions(sql, tx.connection_mut().dialect(), level)
        }));
        Ok(JoinedQuery {
            source: self.source,
            columns: self.columns,
            joins: self.joins,
            order: self.order,
            decode: Box::new(move |row| {
                let matched = row.0.try_get::<bool>(present.as_str())?;
                Ok((
                    (self.decode)(row)?,
                    matched.then(|| fields.read(row)).transpose()?,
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
            order: self.order,
            decode: Box::new(move |row| Ok(build((self.decode)(row)?))),
        }
    }

    pub(super) fn next_alias(&self) -> usize {
        self.joins.len() + 1
    }

    pub(super) fn select_sql(&self, tx: &mut Transaction, key: &str) -> Result<Sql> {
        let dialect = tx.connection_mut().dialect();
        let mut sql = db::query(format!("SELECT {key}"));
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
            join(tx, &mut sql)?;
        }
        Ok(sql)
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
        page(tx, &source, sql, &self.order, window, decode).await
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
    query: &'q Query<M>,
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
        query: &'q Query<M>,
        rows: Page<(M::Id, V)>,
    ) -> Self {
        Self {
            tx,
            query,
            parents: KeyedPage::new(rows),
        }
    }

    fn attach<T>(
        self,
        mut by_key: HashMap<M::Id, Vec<T>>,
    ) -> Result<RelatedPage<'t, 'q, M, (V, Vec<T>)>> {
        Ok(RelatedPage {
            tx: self.tx,
            query: self.query,
            parents: self
                .parents
                .attach(|id| Ok(by_key.remove(&id).unwrap_or_default()))?,
        })
    }

    /// Attach children matching the supplied query. An empty relation is
    /// an empty vector even when other parents on the page have children.
    pub async fn prefetch<C: Model, S: BatchProjection<C>>(
        self,
        via: Column<C, impl Relation<M> + Store + 'static>,
        children: S,
    ) -> Result<RelatedPage<'t, 'q, M, (V, Vec<S::Output>)>> {
        let rows = self
            .tx
            .prefetch(self.query, self.parents.keys(), via, children)
            .await?;
        self.attach(rows)
    }

    /// Attach targets of the visible link rows. Link and target predicates,
    /// order, organization and parameter limits follow Transaction::prefetch_through.
    pub async fn prefetch_through<L: Model, C: Model, S: BatchProjection<C>>(
        self,
        links: &Query<L>,
        from: Column<L, impl Relation<M> + Store + 'static>,
        to: Column<L, impl Relation<C> + Store + 'static>,
        targets: S,
    ) -> Result<RelatedPage<'t, 'q, M, (V, Vec<S::Output>)>> {
        let rows = self
            .tx
            .prefetch_through(self.query, self.parents.keys(), links, from, to, targets)
            .await?;
        self.attach(rows)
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

    // Keep the exact page, key order and lookahead through each attachment.
    pub(crate) fn attach<T>(
        self,
        mut related: impl FnMut(M::Id) -> Result<T>,
    ) -> Result<KeyedPage<M, (V, T)>> {
        let mut keys = self.keys.iter().copied();
        let rows = self.rows.try_map(|row| {
            let id = keys.next().ok_or(Error::Storage)?;
            Ok::<_, Error>((row, related(id)?))
        })?;
        Ok(KeyedPage {
            keys: self.keys,
            rows,
        })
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
