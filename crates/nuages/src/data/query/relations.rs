//! Explicit, typed reads for storage-only models. No model is reconstructed
//! from a partial row, and no relation performs I/O after the query finishes.
use std::{any::TypeId, collections::HashMap, slice::Iter};

use super::{
    Column, Dialect, Field, Kind, Model, Page, QuerySet, RecordKey, Relation, Row, SortDirection,
    Sql, Store, batch::GROUP_BINDS, bind_key, db, decode_page, ident, paging, registered,
};
use crate::{
    Error, Result,
    data::{Bounds, HasColumns, ProjectionSpan, ProjectionWindow, Transaction},
};

mod batch;
mod validation;
pub use batch::BatchProjection;
mod eager;
mod filters;
mod keyed;
pub mod load;
mod many;
pub use many::ManyToMany;
mod output;
pub use eager::{JoinedQuery, KeyedPage, RelatedPage};
pub(super) use output::{GroupKey, group_keys};
pub use output::{Projected, ProjectionOrder, ProjectionRows, SetQuery};

mod sealed {
    pub trait Columns {}
}

/// A typed selection of columns on one model. Pass a column or a tuple of
/// columns. Tuples can be nested and the result has the same structure.
pub trait Selection<M: Model>: Projected<M> + Copy {
    #[doc(hidden)]
    fn fields(self, out: &mut Vec<&'static Field>) -> Result<()>;
    /// Declaration metadata, including write-only inputs. Never use this
    /// for SQL projections, which must go through `fields` above.
    #[doc(hidden)]
    fn declared_fields(self, out: &mut Vec<&'static Field>);
}

/// A borrowed query plus selected columns, ready for a transaction to check
/// against its registered models and current organization.
pub struct Projection<'q, M, S> {
    pub(super) query: &'q QuerySet<M>,
    pub(super) selection: S,
}

impl<M, S: Copy> Copy for Projection<'_, M, S> {}
impl<M, S: Clone> Clone for Projection<'_, M, S> {
    fn clone(&self) -> Self {
        Self {
            query: self.query,
            selection: self.selection.clone(),
        }
    }
}

impl<M: Model> QuerySet<M> {
    // A related resource adds an IN list and two bound paging arguments
    // after applying its own policy. Reserve room for those existing binds.
    pub(crate) fn page_key_capacity(&self, dialect: Dialect) -> Result<usize> {
        self.key_capacity(dialect, 2)
    }

    pub(crate) fn key_capacity(&self, dialect: Dialect, extra: usize) -> Result<usize> {
        let mut sql = db::query("");
        self.predicates(&mut sql, dialect)?;
        batch_width(dialect, sql.bind_count() + extra)
    }

    /// Select typed values without loading a full model. Private, write-only
    /// and omitted schema columns cannot be selected.
    pub fn project<S: Projected<M>>(&self, selection: S) -> Projection<'_, M, S> {
        Projection {
            query: self,
            selection,
        }
    }

    /// Build a [Self::project] selection once from this model's typed columns.
    /// The projection borrows the current query, including its filters and order.
    /// For example, `products.project_with(|p| (p.id, p.price)).all(tx).await?`.
    pub fn project_with<S: Projected<M>>(
        &self,
        selection: impl FnOnce(&M::Columns) -> S,
    ) -> Projection<'_, M, S>
    where
        M: HasColumns,
    {
        self.project(selection(M::cols()))
    }
}

// Column::__new is used by the derive. Recheck its metadata on every path
// that can select an extra column or use it to load a relationship.
pub(super) fn selected<M: Model, T: Store + 'static>(
    column: Column<M, T>,
) -> Result<&'static Field> {
    let field = typed(column)?;
    if !M::COLUMNS.contains(&field.column) {
        return Err(Error::Forbidden);
    }
    Ok(field)
}

pub(super) fn typed<M: Model, T: Store + 'static>(column: Column<M, T>) -> Result<&'static Field> {
    let field = registered::<M>(column.field())?;
    if field.kind != T::KIND
        || field.nullable != T::NULLABLE
        || field.target != T::TARGET
        || field.target_columns != T::TARGET_COLUMNS
        || (field.kind.is_key() && TypeId::of::<T>() != TypeId::of::<M::Id>())
    {
        return Err(Error::Invalid("projection"));
    }
    Ok(field)
}

pub(super) fn unique_reference<M: Model>(field: &Field) -> bool {
    field.unique
        || M::UNIQUE.iter().any(|key| {
            key.contains(&field.name)
                && key.iter().all(|c| *c == field.name || Some(*c) == M::SCOPE)
        })
}

pub(super) fn reference<M: Model, T: Model>(
    column: Column<M, impl Relation<T> + Store + 'static>,
) -> Result<&'static Field> {
    let field = selected(column)?;
    if field.target != Some(T::TABLE)
        || !matches!(
            (field.kind, T::KEY_KIND),
            (Kind::Ref, Kind::Key) | (Kind::UuidRef, Kind::UuidKey)
        )
    {
        return Err(Error::Invalid("relation"));
    }
    Ok(field)
}

impl<M: Model, R: Store + 'static> Column<M, R> {
    // A tenant identifier is bound by the server and normally absent
    // from the public projection. Check its type without publishing it.
    pub(crate) fn scopes<T: Model>(self) -> bool
    where
        R: Relation<T>,
    {
        typed(self).is_ok_and(|f| {
            M::SCOPE == Some(f.name)
                && !f.nullable
                && f.target == Some(T::TABLE)
                && matches!(
                    (f.kind, T::KEY_KIND),
                    (Kind::Ref, Kind::Key) | (Kind::UuidRef, Kind::UuidKey)
                )
        })
    }
    pub(crate) fn references<T: Model>(self) -> bool
    where
        R: Relation<T>,
    {
        reference::<M, T>(self).is_ok()
    }
}

impl<M, T> sealed::Columns for Column<M, T> {}
impl<M: Model, T: Store + Send + 'static> Selection<M> for Column<M, T> {
    fn declared_fields(self, out: &mut Vec<&'static Field>) {
        out.push(self.field());
    }

    fn fields(self, out: &mut Vec<&'static Field>) -> Result<()> {
        out.push(selected(self)?);
        Ok(())
    }
}

macro_rules! tuple {
    ($($ty:ident:$index:tt),+) => {
        impl<$($ty: sealed::Columns),+> sealed::Columns for ($($ty,)+) {}
        impl<M: Model, $($ty: Selection<M>),+> Selection<M> for ($($ty,)+) {
            fn declared_fields(self, out: &mut Vec<&'static Field>) {
                $(self.$index.declared_fields(out);)+
            }

            fn fields(self, out: &mut Vec<&'static Field>) -> Result<()> {
                $(self.$index.fields(out)?;)+
                Ok(())
            }
        }
        impl<M: Model, $($ty: Projected<M>),+> Projected<M> for ($($ty,)+) {
            type Output = ($($ty::Output,)+);
            fn write(&self, out: &mut output::Outputs) -> Result<()> {
                $(self.$index.write(out)?;)+
                Ok(())
            }

            fn decode(row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output> {
                Ok(($($ty::decode(row, aliases)?,)+))
            }
        }
    };
}
tuple!(A:0);
tuple!(A:0,B:1);
tuple!(A:0,B:1,C:2);
tuple!(A:0,B:1,C:2,D:3);
tuple!(A:0,B:1,C:2,D:3,E:4);
tuple!(A:0,B:1,C:2,D:3,E:4,F:5);
tuple!(A:0,B:1,C:2,D:3,E:4,F:5,G:6);
tuple!(A:0,B:1,C:2,D:3,E:4,F:5,G:6,H:7);

// A joined query is assembled before it has a connection. Retain the
// fields until the SQL dialect is known, including for nested projections.
#[derive(Clone)]
struct SelectedFields {
    level: usize,
    fields: Vec<&'static Field>,
    aliases: Vec<String>,
}

impl SelectedFields {
    fn new(level: usize, prefix: &str, fields: Vec<&'static Field>) -> Self {
        let aliases = (0..fields.len()).map(|i| format!("${prefix}{i}")).collect();
        Self {
            level,
            fields,
            aliases,
        }
    }

    fn sql(&self, dialect: Dialect) -> String {
        self.fields
            .iter()
            .zip(&self.aliases)
            .map(|(field, alias)| {
                format!(
                    "{} AS {}",
                    field.expression(dialect, self.level),
                    ident(alias)
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub(super) struct Selected<T> {
    fields: SelectedFields,
    decode: fn(&Row, &mut Iter<'_, String>) -> Result<T>,
}

impl<T> Selected<T> {
    pub(super) fn sql(&self, dialect: Dialect) -> String {
        self.fields.sql(dialect)
    }
    pub(super) fn read(&self, row: &Row) -> Result<T> {
        (self.decode)(row, &mut self.fields.aliases.iter())
    }
}

/// Aliases are positional within each selection. Two models may share all
/// their physical column names, including when a model joins itself.
pub(super) fn select<M: Model, S: Selection<M>>(
    selection: S,
    level: usize,
    prefix: &str,
) -> Result<Selected<S::Output>> {
    let mut fields = Vec::new();
    selection.fields(&mut fields)?;
    Ok(Selected {
        fields: SelectedFields::new(level, prefix, fields),
        decode: S::decode,
    })
}

pub(super) fn bind_limit(dialect: Dialect) -> usize {
    // SQLx's two server protocols use u16 counts. SQLite 3.38+ defaults
    // to 32766 variables. A stricter driver setting still fails explicitly.
    match dialect {
        Dialect::Sqlite => 32_766,
        Dialect::Postgres | Dialect::MySql => usize::from(u16::MAX),
    }
}

pub(super) fn batch_width(dialect: Dialect, reserved: usize) -> Result<usize> {
    let width = bind_limit(dialect)
        .saturating_sub(reserved)
        .min(GROUP_BINDS);
    if width == 0 {
        return Err(Error::Invalid("query parameter limit"));
    }
    Ok(width)
}

fn joined_order<M: Model>(
    sql: &mut Sql,
    dialect: Dialect,
    relation_order: &[(usize, &'static Field, SortDirection)],
    aliases: &super::paths::JoinAliases,
    query: &QuerySet<M>,
) -> Result<()> {
    for &(level, field, direction) in relation_order {
        // Even a required column can be absent after a LEFT JOIN.
        super::order_term(sql, dialect, level, field, direction, true)?;
        sql.push(", ");
    }
    query.order_with(sql, dialect, 0, Some(aliases))
}

async fn page<M: Model, T: Send>(
    tx: &mut Transaction,
    query: &QuerySet<M>,
    mut sql: Sql,
    relation_order: &[(usize, &'static Field, SortDirection)],
    aliases: &super::paths::JoinAliases,
    window: ProjectionWindow,
    decode: impl Fn(&Row) -> Result<T> + Send,
) -> Result<Page<T>> {
    let conn = tx.connection_mut();
    let dialect = conn.dialect();
    query.predicates(&mut sql, dialect)?;
    sql.push(" ORDER BY ");
    joined_order(&mut sql, dialect, relation_order, aliases, query)?;
    let numbered = match window.0 {
        ProjectionSpan::Page(number, size) => {
            let (limit, offset) = paging(number, size)?;
            sql.push(" LIMIT ")
                .push_bind(limit)
                .push(" OFFSET ")
                .push_bind(offset);
            Some((number, size))
        }
        ProjectionSpan::Rows(bounds) => {
            bounds.apply(&mut sql, dialect);
            None
        }
    };
    if sql.bind_count() > bind_limit(dialect) {
        return Err(Error::Invalid("query parameter limit"));
    }
    if let Some((number, size)) = numbered {
        decode_page(sql.fetch_all(conn).await?, number, size, decode)
    } else {
        let items = sql.collect_rows(conn, move |row| decode(&Row(row))).await?;
        Ok(Page::exact_range(items))
    }
}

// Explicit through queries retain one result per link. A declared
// collection describes a set of targets, including for a payload model
// whose two endpoints need not be unique together.
#[derive(Clone, Copy)]
enum Membership {
    Links,
    Targets,
}

impl Transaction {
    /// Read a page of parents and at most one matching target per parent.
    /// A null FK or an excluded target yields `None`. A visible target whose
    /// selected value is NULL yields `Some(None)`. Select the parent's FK
    /// explicitly if its nullability also matters.
    pub async fn join_page<M: Model, S: Selection<M>, T: Model, U: Selection<T>>(
        &mut self,
        parents: Projection<'_, M, S>,
        via: Column<M, impl Relation<T> + Store + 'static>,
        targets: Projection<'_, T, U>,
        number: u32,
        size: u32,
    ) -> Result<Page<(S::Output, Option<U::Output>)>> {
        // Existing join_page callers expect the parent query to own the order.
        JoinedQuery::new(parents)?
            .forward(via, targets, false)?
            .page(self, number, size)
            .await
    }

    /// Fetch the selected children of these parent keys in bounded batches.
    /// The parent query is reapplied in each statement. Only parents with
    /// visible matches appear, in a map whose lists follow the child order.
    pub async fn prefetch<M: Model, C: Model, S: BatchProjection<C>>(
        &mut self,
        parents: &QuerySet<M>,
        ids: &[M::Id],
        via: Column<C, impl Relation<M> + Store + 'static>,
        children: S,
    ) -> Result<HashMap<M::Id, Vec<S::Output>>> {
        let field = reference::<C, M>(via)?;
        self.related_rows::<M, C, C, S>(parents, ids, field, None, children, Bounds::default())
            .await
    }

    /// Load a many-to-many relationship through an explicitly filtered model.
    /// Every visible link contributes one matching target. Use a unique key on
    /// the pair for set membership. Explicit link ordering precedes target
    /// ordering. No link can duplicate the parent page.
    pub async fn prefetch_through<M: Model, L: Model, C: Model, S: BatchProjection<C>>(
        &mut self,
        parents: &QuerySet<M>,
        ids: &[M::Id],
        links: &QuerySet<L>,
        from: Column<L, impl Relation<M> + Store + 'static>,
        to: Column<L, impl Relation<C> + Store + 'static>,
        children: S,
    ) -> Result<HashMap<M::Id, Vec<S::Output>>> {
        let from = reference::<L, M>(from)?;
        let to = reference::<L, C>(to)?;
        self.related_rows(
            parents,
            ids,
            from,
            Some((links, to, Membership::Links)),
            children,
            Bounds::default(),
        )
        .await
    }

    async fn related_rows<M: Model, C: Model, L: Model, S: BatchProjection<C>>(
        &mut self,
        parents: &QuerySet<M>,
        ids: &[M::Id],
        via: &Field,
        through: Option<(&QuerySet<L>, &Field, Membership)>,
        children: S,
        bounds: Bounds,
    ) -> Result<HashMap<M::Id, Vec<S::Output>>> {
        self.collect_related::<M, C, L, S, _>(
            parents,
            ids,
            via,
            through,
            children,
            bounds,
            HashMap::new(),
        )
        .await
    }

    // A named result may need several owned copies of a child for repeated
    // parent keys. Keep its decoding at the row boundary on the normal query.
    async fn collect_related<
        M: Model,
        C: Model,
        L: Model,
        S: BatchProjection<C>,
        R: keyed::Collect<M::Id, S::Output>,
    >(
        &mut self,
        parents: &QuerySet<M>,
        ids: &[M::Id],
        via: &Field,
        through: Option<(&QuerySet<L>, &Field, Membership)>,
        children: S,
        bounds: Bounds,
        mut grouped: R,
    ) -> Result<R> {
        let parents = self.prepare(parents)?;
        let children = children.__joined()?;
        let targets = self.prepare(children.source)?;
        // A declared unique pair (possibly scoped) already guarantees one
        // row per target. Otherwise use a semi-join *before* numbering.
        let distinct = through.is_some_and(|(_, to, mode)| {
            matches!(mode, Membership::Targets)
                && !via.unique
                && !to.unique
                && !L::UNIQUE.iter().any(|key| {
                    key.iter().all(|name| {
                        *name == via.name || *name == to.name || Some(*name) == L::SCOPE
                    })
                })
        });
        let through = through
            .map(|(query, to, _)| self.prepare(query).map(|query| (query, to)))
            .transpose()?;
        // The grouping key is itself a returned value.
        selected(Column::<M, M::Id>::__new(M::field("id")?))?;
        let dialect = self.connection_mut().dialect();
        // The child's own joins occupy q1..qN. Reserve distinct aliases
        // for the optional link and the authorized parent.
        let link_level = children.next_alias();
        let parent_level = link_level + usize::from(through.is_some());
        let order = |sql: &mut Sql| -> Result<()> {
            if let Some((links, _)) = &through
                && !distinct
            {
                if !links.explicit_order(sql, dialect, link_level)? {
                    joined_order(sql, dialect, &children.order, &children.aliases, &targets)?;
                    sql.push(format!(", q{link_level}.id ASC"));
                }
            } else {
                joined_order(sql, dialect, &children.order, &children.aliases, &targets)?;
            }
            Ok(())
        };
        // Partition after applying the parent, link and child scopes. Limiting
        // the outer statement would give the first parent the whole budget.
        let offset = i64::from(bounds.offset.unwrap_or_default());
        let end = bounds.limit.map(|n| offset + i64::from(n));
        let ranged = offset > 0 || end.is_some();
        let build = |tx: &mut Transaction| -> Result<Sql> {
            let mut sql = db::query(if ranged {
                "SELECT * FROM (SELECT "
            } else {
                "SELECT "
            });
            sql.push(format!("q{parent_level}.id AS \"$parent\", "));
            if ranged {
                sql.push(format!(
                    "ROW_NUMBER() OVER (PARTITION BY q{parent_level}.id ORDER BY "
                ));
                order(&mut sql)?;
                sql.push(") AS \"$position\", ");
            }
            children.write_selection(tx, &mut sql)?;
            if let Some((links, to)) = &through
                && distinct
            {
                sql.push(format!(
                    " JOIN {} AS q{parent_level} ON EXISTS (SELECT 1 FROM {} AS q{link_level} WHERE q{link_level}.{} = q0.id AND q{link_level}.{} = q{parent_level}.id AND ",
                    ident(M::TABLE), ident(L::TABLE), ident(to.column), ident(via.column),
                ));
                links.conditions(&mut sql, dialect, link_level)?;
                sql.push(") AND ");
            } else {
                let source = if let Some((links, to)) = &through {
                    sql.push(format!(
                        " JOIN {} AS q{link_level} ON q{link_level}.{} = q0.id AND ",
                        ident(L::TABLE),
                        ident(to.column)
                    ));
                    links.conditions(&mut sql, dialect, link_level)?;
                    link_level
                } else {
                    0
                };
                sql.push(format!(
                    " JOIN {} AS q{parent_level} ON q{parent_level}.id = q{source}.{} AND ",
                    ident(M::TABLE),
                    ident(via.column)
                ));
            }
            parents.conditions(&mut sql, dialect, parent_level)?;
            targets.predicates(&mut sql, dialect)?;
            sql.push(format!(" AND q{parent_level}.id IN ("));
            Ok(sql)
        };

        // Compile the scopes even on an empty page. Unauthorized nested
        // predicates must fail before any shortcut based on the input keys.
        let mut sql = build(self)?;
        if ids.is_empty() || bounds.limit == Some(0) {
            return Ok(grouped);
        }
        // A window's sort keys are already in the statement prefix. For
        // an unbounded batch, scoped path lookups bind after the key list.
        let suffix_binds = if ranged {
            usize::from(offset > 0) + usize::from(end.is_some())
        } else if targets.source.order.iter().any(|term| term.is_related())
            || through
                .as_ref()
                .is_some_and(|(links, _)| links.source.order.iter().any(|term| term.is_related()))
        {
            let mut suffix = db::query("");
            order(&mut suffix)?;
            suffix.bind_count()
        } else {
            0
        };
        let width = batch_width(dialect, sql.bind_count() + suffix_binds)?;
        let mut keys = ids.to_vec();
        keys.sort_unstable_by_key(|k| k.object_id());
        keys.dedup();
        let mut batches = keys.chunks(width).peekable();
        while let Some(chunk) = batches.next() {
            for (i, key) in chunk.iter().enumerate() {
                if i != 0 {
                    sql.push(",");
                }
                bind_key(&mut sql, key.object_id(), dialect, M::field("id")?.native);
            }
            sql.push(")");
            if ranged {
                sql.push(") AS ranked WHERE ");
                if offset > 0 {
                    sql.push("\"$position\" > ").push_bind(offset);
                    if end.is_some() {
                        sql.push(" AND ");
                    }
                }
                if let Some(end) = end {
                    sql.push("\"$position\" <= ").push_bind(end);
                }
                sql.push(" ORDER BY \"$parent\", \"$position\"");
            } else {
                sql.push(" ORDER BY ");
                order(&mut sql)?;
            }
            sql.collect_rows(self.connection_mut(), |row| {
                let row = Row(row);
                grouped.child(M::Id::read(&row, "$parent")?, || (children.decode)(&row))
            })
            .await?;
            if batches.peek().is_none() {
                break;
            }
            sql = build(self)?;
        }
        Ok(grouped)
    }
}
