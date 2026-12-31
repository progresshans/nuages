//! Typed result columns. A distinct page cannot include an implicit row ID:
//! it would turn every distinct tuple back into a set of individual rows.
use super::super::{Marker, Order, ValueExpr, change::read_result, paths::Aliases};
use super::*;
use crate::data::{QueryPlan, SqlPreview};
use std::marker::PhantomData;
mod paths;
mod sets;
pub use sets::SetQuery;

/// One column, expression or tuple for projections and group keys.
/// Joins and prefetch keys use [Selection] for concrete model columns.
pub trait Projected<M: Model>: sealed::Columns + Send + Sync {
    type Output: Send + 'static;
    #[doc(hidden)]
    fn write(&self, out: &mut Outputs) -> Result<()>;
    #[doc(hidden)]
    fn decode(row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output>;
}

#[doc(hidden)]
pub struct Outputs {
    sql: Sql,
    dialect: Dialect,
    names: Vec<String>,
    slots: Vec<Slot>,
    prefix: &'static str,
    joins: Option<crate::data::paths::ScalarJoins>,
}

struct Slot {
    column: Option<&'static Field>,
    related: Option<(TypeId, &'static Field)>,
    nullable: bool,
    kind: Kind,
}

impl Outputs {
    fn columns<M: Model, S: Projected<M>>(
        selection: &S,
        dialect: Dialect,
        distinct: bool,
    ) -> Result<Self> {
        let sql = db::query(if distinct {
            "SELECT * FROM (SELECT DISTINCT "
        } else {
            "SELECT "
        });
        Self::write_columns::<M, S>(selection, dialect, sql)
    }

    fn write_columns<M: Model, S: Projected<M>>(
        selection: &S,
        dialect: Dialect,
        sql: Sql,
    ) -> Result<Self> {
        let mut out = Self {
            sql,
            dialect,
            names: vec![],
            slots: vec![],
            prefix: "p",
            joins: None,
        };
        selection.write(&mut out)?;
        Ok(out)
    }

    fn source<M: Model>(&mut self, query: &QuerySet<M>) -> Result<()> {
        self.sql.push(" FROM ").push(ident(M::TABLE)).push(" AS q0");
        if let Some(joins) = &self.joins {
            joins.write(&mut self.sql, self.dialect, query.source.organization)?;
        }
        query.predicates(&mut self.sql, self.dialect)
    }

    fn check_binds(&self) -> Result<()> {
        if self.sql.bind_count() > bind_limit(self.dialect) {
            return Err(Error::Invalid("query parameter limit"));
        }
        Ok(())
    }

    // Positional reads and counts do not sort, but still validate the same
    // explicit order as a visible page. Hidden keys are never order inputs.
    fn check_order<M: Model>(&self, query: &QuerySet<M>, distinct: bool) -> Result<()> {
        if distinct {
            self.selected_order(
                Some(query),
                &Options {
                    distinct,
                    ..Options::default()
                },
            )?;
        } else {
            query.order_terms(&mut db::query(""), self.dialect, 0)?;
        }
        Ok(())
    }

    fn finish(mut self, page: Option<(i64, i64)>, top: Option<u32>) -> Result<Self> {
        if let Some((mut limit, offset)) = page {
            if let Some(top) = top {
                limit = limit.min((i64::from(top) - offset).max(0));
            }
            self.sql
                .push(" LIMIT ")
                .push_bind(limit)
                .push(" OFFSET ")
                .push_bind(offset);
        } else if let Some(top) = top {
            self.sql.push(" LIMIT ").push_bind(i64::from(top));
        }
        self.check_binds()?;
        Ok(self)
    }

    async fn collect<M: Model, S: Projected<M>>(
        self,
        conn: &mut db::Conn,
    ) -> Result<Vec<S::Output>> {
        self.sql
            .collect_rows(conn, |row| S::decode(&Row(row), &mut self.names.iter()))
            .await
    }

    async fn page<M: Model, S: Projected<M>>(
        self,
        conn: &mut db::Conn,
        number: u32,
        size: u32,
    ) -> Result<Page<S::Output>> {
        decode_page(self.sql.fetch_all(conn).await?, number, size, |row| {
            S::decode(row, &mut self.names.iter())
        })
    }

    fn preview(self) -> Result<SqlPreview> {
        Ok(SqlPreview {
            bind_count: self.sql.bind_count(),
            sql: self.sql.preview_sql(self.dialect)?,
        })
    }

    async fn stream<M: Model, S: Projected<M>, F: Future<Output = Result<()>>>(
        self,
        conn: &mut db::Conn,
        visit: impl FnMut(S::Output) -> F,
    ) -> Result<u64> {
        self.sql
            .stream(
                conn,
                |row| S::decode(&Row(row), &mut self.names.iter()),
                visit,
            )
            .await
    }

    fn start(&mut self) {
        if !self.names.is_empty() {
            self.sql.push(", ");
        }
    }

    fn end(&mut self, name: Option<&str>, slot: Slot) {
        let alias = name.map_or_else(
            || format!("${}{}", self.prefix, self.names.len()),
            str::to_owned,
        );
        self.sql.push(" AS ").push(ident(&alias));
        self.names.push(alias);
        self.slots.push(slot);
    }

    fn position(&self, key: &SortKey) -> Result<usize> {
        self.slots
            .iter()
            .zip(&self.names)
            .position(|(slot, alias)| key.matches(slot.column, slot.related, alias))
            .ok_or(Error::Invalid(
                "order by a selected column or named expression",
            ))
    }

    // Resolve the user's complete order independently of emitting SQL.
    // A set count or existence check has the same selected-key contract,
    // even though sorting would not change the answer.
    fn selected_order<M: Model>(
        &self,
        inherited: Option<&QuerySet<M>>,
        options: &Options<M>,
    ) -> Result<Vec<(usize, SortDirection)>> {
        let mut terms = Vec::new();
        let mut seen = vec![false; self.names.len()];
        let mut add = |index: usize, direction| {
            if !seen[index] {
                terms.push((index, direction));
                seen[index] = true;
            }
        };
        if options.distinct {
            // A distinct result has no hidden source columns.
            for term in inherited.into_iter().flat_map(|q| &q.source.order) {
                add(
                    self.position(&SortKey::from_order(*term))?,
                    term.direction(),
                );
            }
        }
        for order in &options.order {
            add(self.position(&order.key)?, order.direction);
        }
        if options.distinct {
            for i in 0..self.names.len() {
                add(i, SortDirection::ASC);
            }
        }
        if terms
            .iter()
            .any(|(i, _)| self.slots[*i].kind == Kind::Document)
        {
            return Err(Error::Invalid("JSON document ordering"));
        }
        Ok(terms)
    }

    fn order<M: Model>(&mut self, query: Option<&QuerySet<M>>, options: &Options<M>) -> Result<()> {
        self.sql.push(" ORDER BY ");
        let inherited = query.filter(|_| options.inherit_order);
        let aliases = self.joins.as_ref().map(|joins| joins as &dyn Aliases);
        if !options.distinct && options.order.is_empty() {
            if let Some(source) = inherited {
                return source.order_with(&mut self.sql, self.dialect, 0, aliases);
            }
            // clear_ordering() discards the borrowed query's explicit order,
            // returning to the model order without adding keys to DISTINCT.
            if let Some(source) = query
                && source.write_order_with(
                    &mut self.sql,
                    self.dialect,
                    0,
                    true,
                    aliases,
                    M::DEFAULT_ORDER,
                )?
            {
                return Ok(());
            }
            QuerySet::<M>::implicit_order(&mut self.sql, 0);
            return Ok(());
        }
        let terms = self.selected_order(inherited, options)?;
        if !options.distinct
            && let Some(source) = inherited
            && source.write_order_with(
                &mut self.sql,
                self.dialect,
                0,
                true,
                aliases,
                &source.source.order,
            )?
        {
            // A source key already resolved all ties. Otherwise the new
            // terms go between the source order and its implicit key.
            return Ok(());
        }
        let mut separated = false;
        for (index, direction) in terms {
            if separated {
                self.sql.push(", ");
            }
            separated = true;
            let slot = &self.slots[index];
            let column = ident(&self.names[index]);
            direction.column(&mut self.sql, self.dialect, &column, slot.nullable)?;
            if !options.distinct && slot.column.is_some_and(|field| field.kind.is_key()) {
                return Ok(());
            }
        }
        if !options.distinct {
            if separated {
                self.sql.push(", ");
            }
            QuerySet::<M>::implicit_order(&mut self.sql, 0);
        }
        Ok(())
    }
}

impl<M: Model, T: Store + Send + 'static> Projected<M> for Column<M, T> {
    type Output = T;
    fn write(&self, out: &mut Outputs) -> Result<()> {
        let field = selected(*self)?;
        out.start();
        out.sql.push(field.expression(out.dialect, 0));
        out.end(
            None,
            Slot {
                column: Some(field),
                related: None,
                nullable: field.nullable,
                kind: field.kind,
            },
        );
        Ok(())
    }

    fn decode(row: &Row, aliases: &mut Iter<'_, String>) -> Result<T> {
        T::read(row, aliases.next().ok_or(Error::Internal)?)
    }
}

impl<M, T> sealed::Columns for ValueExpr<M, T> {}
impl<M: Model, T: Store + Send + 'static> Projected<M> for ValueExpr<M, T> {
    type Output = T;
    fn write(&self, out: &mut Outputs) -> Result<()> {
        if let Some(name) = self.alias {
            if name.is_empty()
                || name.len() > 63
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || M::FIELDS.iter().any(|f| {
                    f.name.eq_ignore_ascii_case(name) || f.column.eq_ignore_ascii_case(name)
                })
                || out.names.iter().any(|s| s.eq_ignore_ascii_case(name))
            {
                return Err(Error::Invalid("expression alias"));
            }
        }
        out.start();
        self.render(&mut out.sql, out.dialect, 0)?;
        out.end(
            self.alias,
            Slot {
                column: None,
                related: None,
                nullable: T::NULLABLE,
                kind: T::KIND,
            },
        );
        Ok(())
    }

    fn decode(row: &Row, aliases: &mut Iter<'_, String>) -> Result<T> {
        read_result(row, aliases.next().ok_or(Error::Internal)?)
    }
}

enum SortKey {
    Column(&'static Field),
    Related(TypeId, &'static Field),
    Name(Option<&'static str>),
}

impl SortKey {
    fn from_order<M>(term: Order<M>) -> Self {
        match term.path_id() {
            Some(id) => Self::Related(id, term.field()),
            None => Self::Column(term.field()),
        }
    }

    fn matches(
        &self,
        column: Option<&Field>,
        related: Option<(TypeId, &Field)>,
        alias: &str,
    ) -> bool {
        match self {
            Self::Column(f) => column == Some(*f),
            Self::Related(path, field) => related == Some((*path, *field)),
            Self::Name(name) => *name == Some(alias),
        }
    }
}

/// The physical source is available only for real columns. Every key
/// retains its projected alias for decoding, including nested tuples.
pub(in crate::data::query) struct GroupKey {
    pub field: Option<&'static Field>,
    pub alias: String,
    pub nullable: bool,
    pub reference: String,
}

pub(in crate::data::query) fn group_keys<M: Model, K: Projected<M>>(
    keys: &K,
    dialect: Dialect,
) -> Result<(Vec<GroupKey>, Option<Sql>)> {
    let mut out = Outputs {
        sql: db::query("WITH \"$group_input\" AS (SELECT "),
        dialect,
        names: vec![],
        slots: vec![],
        prefix: "group",
        joins: None,
    };
    keys.write(&mut out)?;
    let computed = out.slots.iter().any(|s| {
        s.column
            .is_none_or(|f| f.native && dialect != Dialect::Sqlite)
    });
    let mut groups = Vec::with_capacity(out.slots.len());
    for (alias, slot) in out.names.into_iter().zip(out.slots) {
        if slot.kind == Kind::Document {
            return Err(Error::Invalid("JSON document grouping"));
        }
        let source = match slot.column {
            Some(f) if !computed => f.column,
            _ => &alias,
        };
        groups.push(GroupKey {
            reference: format!("q0.{}", ident(source)),
            alias,
            field: slot.column,
            nullable: slot.nullable,
        });
    }
    Ok((groups, computed.then_some(out.sql)))
}

/// An explicit order over a selected column or a named result.
pub struct ProjectionOrder<M> {
    key: SortKey,
    pub(in crate::data::query) direction: SortDirection,
    marker: Marker<M>,
}

impl<M> ProjectionOrder<M> {
    /// Place NULL before all non-NULL results.
    #[must_use]
    pub fn nulls_first(mut self) -> Self {
        self.direction.nulls_first = true;
        self
    }

    /// Restore the default placement after all non-NULL results.
    #[must_use]
    pub fn nulls_last(mut self) -> Self {
        self.direction.nulls_first = false;
        self
    }

    pub(in crate::data::query) fn group_position(&self, keys: &[GroupKey]) -> Result<usize> {
        keys.iter()
            .position(|key| self.key.matches(key.field, None, &key.alias))
            .ok_or(Error::Invalid("order by a selected group key"))
    }

    /// A bound group's sort input must be a visible local field. An alias
    /// is resolved against the already checked selection during compilation.
    pub(in crate::data::query) fn group_input(&self) -> Result<Option<&'static Field>> {
        match &self.key {
            SortKey::Column(field) => Ok(Some(*field)),
            SortKey::Related(..) => Err(Error::Forbidden),
            SortKey::Name(_) => Ok(None),
        }
    }
}

impl<M> From<Order<M>> for ProjectionOrder<M> {
    fn from(value: Order<M>) -> Self {
        Self {
            key: SortKey::from_order(value),
            direction: value.direction(),
            marker: PhantomData,
        }
    }
}
impl<M, T> ValueExpr<M, T> {
    pub fn asc(&self) -> ProjectionOrder<M> {
        ProjectionOrder {
            key: SortKey::Name(self.alias),
            direction: SortDirection::ASC,
            marker: PhantomData,
        }
    }
    pub fn desc(&self) -> ProjectionOrder<M> {
        ProjectionOrder {
            key: SortKey::Name(self.alias),
            direction: SortDirection::DESC,
            marker: PhantomData,
        }
    }
}

struct Options<M> {
    distinct: bool,
    inherit_order: bool,
    order: Vec<ProjectionOrder<M>>,
    limit: Option<u32>,
}

impl<M> Default for Options<M> {
    fn default() -> Self {
        Self {
            distinct: false,
            inherit_order: true,
            order: vec![],
            limit: None,
        }
    }
}

/// A reusable projection with its own result ordering and bounds.
pub struct ProjectionRows<'q, M, S> {
    projection: Projection<'q, M, S>,
    options: Options<M>,
}

impl<'q, M: Model, S: Projected<M>> Projection<'q, M, S> {
    fn rows(self) -> ProjectionRows<'q, M, S> {
        ProjectionRows {
            projection: self,
            options: Options::default(),
        }
    }
    pub fn distinct(self) -> ProjectionRows<'q, M, S> {
        self.rows().distinct()
    }
    /// Replace the source order with selected columns or named results.
    #[must_use]
    pub fn order_by_expr(
        self,
        order: impl crate::data::OrderTerms<ProjectionOrder<M>>,
    ) -> ProjectionRows<'q, M, S> {
        self.rows().order_by_expr(order)
    }
    /// Drop the source order without altering the borrowed query.
    #[must_use]
    pub fn clear_ordering(self) -> ProjectionRows<'q, M, S> {
        self.rows().clear_ordering()
    }

    crate::data::sort_selectors!(pub for M => ProjectionRows<'q, M, S>,ProjectionOrder<M>);

    pub fn limit(self, count: u32) -> ProjectionRows<'q, M, S> {
        self.rows().limit(count)
    }
    pub async fn page(
        &self,
        tx: &mut Transaction,
        number: u32,
        size: u32,
    ) -> Result<Page<S::Output>> {
        self.read(tx, number, size, &Options::default()).await
    }

    /// Collect typed values in query order without loading full models.
    /// Use [Self::stream] when the result may not fit in memory.
    pub async fn all(&self, tx: &mut Transaction) -> Result<Vec<S::Output>> {
        self.plan(tx, &Options::default(), None)?
            .collect::<M, S>(tx.connection_mut())
            .await
    }

    /// Decode only the selected values, awaiting each visitor before advancing.
    /// Cancellation and visitor errors follow [Transaction::stream].
    pub async fn stream<F: Future<Output = Result<()>>>(
        &self,
        tx: &mut Transaction,
        visit: impl FnMut(S::Output) -> F,
    ) -> Result<u64> {
        self.plan(tx, &Options::default(), None)?
            .stream::<M, S, _>(tx.connection_mut(), visit)
            .await
    }

    /// Inspect the selected columns and placeholders without executing the read.
    pub fn preview_stream(&self, tx: &mut Transaction) -> Result<SqlPreview> {
        self.plan(tx, &Options::default(), None)?.preview()
    }

    /// Explain the final [Self::stream] statement, including result ordering.
    pub async fn explain_stream(&self, tx: &mut Transaction) -> Result<QueryPlan> {
        self.plan(tx, &Options::default(), None)?
            .sql
            .explain(tx.connection_mut())
            .await
    }

    async fn read(
        &self,
        tx: &mut Transaction,
        number: u32,
        size: u32,
        options: &Options<M>,
    ) -> Result<Page<S::Output>> {
        self.plan(tx, options, Some(paging(number, size)?))?
            .page::<M, S>(tx.connection_mut(), number, size)
            .await
    }

    fn plan(
        &self,
        tx: &mut Transaction,
        options: &Options<M>,
        page: Option<(i64, i64)>,
    ) -> Result<Outputs> {
        let query = tx.prepare(self.query)?;
        self.plan_on(&query, tx.connection_mut().dialect(), options, page)
    }

    #[doc(hidden)]
    pub async fn __window(
        &self,
        tx: &mut Transaction,
        window: ProjectionWindow,
    ) -> Result<Page<S::Output>> {
        let query = tx.prepare(self.query)?;
        self.window_on(&query, tx.connection_mut(), window, false)
            .await
    }

    // Use the prepared query so a bound resource retains its authorization,
    // filter and order, and direct storage retains its organization.
    pub(crate) async fn window_on(
        &self,
        query: &QuerySet<M>,
        conn: &mut db::Conn,
        window: ProjectionWindow,
        distinct: bool,
    ) -> Result<Page<S::Output>> {
        let dialect = conn.dialect();
        let options = Options {
            distinct,
            ..Options::default()
        };
        match window.0 {
            ProjectionSpan::Page(number, size) => {
                self.plan_on(query, dialect, &options, Some(paging(number, size)?))?
                    .page::<M, S>(conn, number, size)
                    .await
            }
            ProjectionSpan::Rows(bounds) => {
                let mut out = self.plan_on(query, dialect, &options, None)?;
                bounds.apply(&mut out.sql, dialect);
                out.check_binds()?;
                let items = out.collect::<M, S>(conn).await?;
                Ok(Page::exact_range(items))
            }
        }
    }

    // For a positional result DISTINCT applies within each source key. The
    // key never becomes a slot of the user's tuple or a visible sort column.
    // Keep binds from filters, expressions and joined scopes in the budget.
    pub(crate) async fn get_many_on<V: Send>(
        &self,
        conn: &mut db::Conn,
        ids: &[M::Id],
        distinct: bool,
        build: fn(S::Output) -> V,
    ) -> Result<Vec<Option<V>>> {
        let dialect = conn.dialect();
        let key = M::field("id")?;
        let column = Column::<M, M::Id>::__new(key);
        let select = || -> Result<_> {
            let sql = db::query(if distinct {
                "SELECT DISTINCT "
            } else {
                "SELECT "
            });
            let mut out = Outputs::write_columns::<M, _>(&self.selection, dialect, sql)?;
            let index = out.slots.iter().position(|slot| slot.column == Some(key));
            if index.is_none() {
                out.sql
                    .push(", ")
                    .push(key.expression(dialect, 0))
                    .push(" AS \"$key\"");
            }
            out.source(self.query)?;
            Ok((out, index))
        };
        // Check the plan even for an empty input. Replaying a duplicate
        // position decodes the borrowed row again without a Clone bound.
        let (mut out, index) = select()?;
        out.check_order(self.query, distinct)?;
        let width = batch_width(dialect, out.sql.bind_count())?;
        let (keys, mut results) = crate::data::keyed_rows(ids);
        let mut chunks = keys.chunks(width).peekable();
        while let Some(batch) = chunks.next() {
            out.sql.push(" AND ");
            super::super::predicate(
                &mut out.sql,
                dialect,
                self.query.source.organization,
                &column.is_in(batch.iter().copied()).0,
                0,
            )?;
            let key_name = index.map_or("$key", |i| out.names[i].as_str());
            out.sql
                .collect_rows(conn, |raw| {
                    let row = Row(raw);
                    let id = M::Id::read(&row, key_name)?;
                    let decode = || S::decode(&row, &mut out.names.iter()).map(build);
                    results.insert(id, decode()?, |_| decode())
                })
                .await?;
            if chunks.peek().is_none() {
                break;
            }
            out = select()?.0;
        }
        Ok(results.items)
    }

    /// Count the projected tuples, including NULLs. A presence probe caps
    /// the inner result at one row. No result values cross the connection.
    pub(crate) async fn cardinality_on(
        &self,
        conn: &mut db::Conn,
        distinct: bool,
        probe: bool,
    ) -> Result<i64> {
        let sql = db::query(if distinct {
            "SELECT COUNT(*) FROM (SELECT DISTINCT "
        } else {
            "SELECT COUNT(*) FROM (SELECT "
        });
        let mut out = Outputs::write_columns::<M, _>(&self.selection, conn.dialect(), sql)?;
        out.source(self.query)?;
        if probe {
            out.sql.push(" LIMIT 1");
        }
        out.sql.push(") AS projected_rows");
        out.check_binds()?;
        out.check_order(self.query, distinct)?;
        Ok(out.sql.scalar::<i64>().fetch_one(conn).await?)
    }

    pub(crate) async fn stream_on<F: Future<Output = Result<()>>>(
        &self,
        conn: &mut db::Conn,
        visit: impl FnMut(S::Output) -> F,
    ) -> Result<u64> {
        self.plan_on(self.query, conn.dialect(), &Options::default(), None)?
            .stream::<M, S, _>(conn, visit)
            .await
    }

    fn plan_on(
        &self,
        query: &QuerySet<M>,
        dialect: Dialect,
        options: &Options<M>,
        page: Option<(i64, i64)>,
    ) -> Result<Outputs> {
        let mut out = Outputs::columns::<M, _>(&self.selection, dialect, options.distinct)?;
        out.source(query)?;
        if options.distinct {
            out.sql.push(") AS projected");
        }
        out.order(Some(query), options)?;
        out.finish(page, options.limit)
    }

    pub(in crate::data::query) fn cursor_columns(
        &self,
        query: &QuerySet<M>,
        dialect: Dialect,
        keys: impl Iterator<Item = &'static Field>,
    ) -> Result<super::super::cursor::CursorColumns> {
        let mut out = Outputs::columns::<M, _>(&self.selection, dialect, false)?;
        let mut readers = Vec::new();
        for key in keys {
            let index = M::FIELDS
                .iter()
                .position(|field| field.name == key.name)
                .ok_or(Error::Internal)?;
            let read = M::COLUMN_READERS
                .get(index)
                .copied()
                .ok_or(Error::Invalid("cursor needs column readers"))?;
            let name = if let Some(i) = out
                .slots
                .iter()
                .position(|slot| slot.column.is_some_and(|col| col.name == key.name))
            {
                out.names[i].clone()
            } else {
                // These extra keys never appear in the public tuple. Use
                // reserved aliases so a named calculation cannot shadow one.
                let alias = format!("$cursor{}", readers.len());
                out.sql
                    .push(", ")
                    .push(key.expression(dialect, 0))
                    .push(" AS ")
                    .push(ident(&alias));
                alias
            };
            readers.push((read, name));
        }
        out.source(query)?;
        Ok(super::super::cursor::CursorColumns {
            sql: out.sql,
            names: out.names,
            readers,
        })
    }
}

impl<M: Model, S: Projected<M>> ProjectionRows<'_, M, S> {
    /// Collect the ordered projection with any distinct clause and limit applied in SQL.
    pub async fn all(&self, tx: &mut Transaction) -> Result<Vec<S::Output>> {
        self.projection
            .plan(tx, &self.options, None)?
            .collect::<M, S>(tx.connection_mut())
            .await
    }

    /// Stream the ordered, optionally distinct result with its total cap.
    pub async fn stream<F: Future<Output = Result<()>>>(
        &self,
        tx: &mut Transaction,
        visit: impl FnMut(S::Output) -> F,
    ) -> Result<u64> {
        self.projection
            .plan(tx, &self.options, None)?
            .stream::<M, S, _>(tx.connection_mut(), visit)
            .await
    }

    pub fn preview_stream(&self, tx: &mut Transaction) -> Result<SqlPreview> {
        self.projection.plan(tx, &self.options, None)?.preview()
    }

    /// Explain the final [Self::stream] statement, including result ordering.
    pub async fn explain_stream(&self, tx: &mut Transaction) -> Result<QueryPlan> {
        self.projection
            .plan(tx, &self.options, None)?
            .sql
            .explain(tx.connection_mut())
            .await
    }

    /// Deduplicate just the selected values, before ordering and slicing.
    #[must_use]
    pub fn distinct(mut self) -> Self {
        self.options.distinct = true;
        self
    }
    crate::data::order_methods!(ProjectionOrder<M>, options);
    crate::data::sort_selectors!(pub for M => Self,ProjectionOrder<M>);

    /// Total result cap, including earlier pages.
    #[must_use]
    pub fn limit(mut self, count: u32) -> Self {
        self.options.limit = Some(count);
        self
    }
    pub async fn page(
        &self,
        tx: &mut Transaction,
        number: u32,
        size: u32,
    ) -> Result<Page<S::Output>> {
        self.projection.read(tx, number, size, &self.options).await
    }
}
