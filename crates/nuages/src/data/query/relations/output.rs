//! Typed result columns. A distinct page cannot include an implicit row ID:
//! it would turn every distinct tuple back into a set of individual rows.
use super::super::{Marker, Order, ValueExpr};
use super::*;
use std::marker::PhantomData;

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
}

struct Slot {
    column: Option<&'static Field>,
    nullable: bool,
    kind: Kind,
}

impl Outputs {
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
            .position(|(slot, alias)| key.matches(slot.column, alias))
            .ok_or(Error::Invalid(
                "order by a selected column or named expression",
            ))
    }

    fn order<M: Model>(&mut self, query: &Query<M>, options: &Options<M>) -> Result<()> {
        let mut terms = Vec::new();
        let mut seen = vec![false; self.names.len()];
        let mut add = |index: usize, direction| {
            if !seen[index] {
                terms.push((index, direction));
                seen[index] = true;
            }
        };
        for order in &options.order {
            add(self.position(&order.key)?, order.direction);
        }
        if options.distinct {
            for term in &query.order {
                add(
                    self.position(&SortKey::Column(term.field()))?,
                    term.direction(),
                );
            }
            for i in 0..self.names.len() {
                add(i, SortDirection::ASC);
            }
        }
        self.sql.push(" ORDER BY ");
        let mut separated = false;
        for (index, direction) in terms {
            if separated {
                self.sql.push(", ");
            }
            separated = true;
            let slot = &self.slots[index];
            if slot.kind == Kind::Document {
                return Err(Error::Invalid("JSON document ordering"));
            }
            let column = ident(&self.names[index]);
            direction.column(&mut self.sql, self.dialect, &column, slot.nullable)?;
        }
        if !options.distinct {
            if separated {
                self.sql.push(", ");
            }
            query.order_terms(&mut self.sql, self.dialect, 0)?;
        }
        Ok(())
    }
}

impl<M: Model, T: Store + Send + 'static> Projected<M> for Column<M, T> {
    type Output = T;
    fn write(&self, out: &mut Outputs) -> Result<()> {
        let field = selected(*self)?;
        out.start();
        out.sql.push("q0.").push(ident(field.column));
        out.end(
            None,
            Slot {
                column: Some(field),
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
                nullable: T::NULLABLE,
                kind: T::KIND,
            },
        );
        Ok(())
    }

    fn decode(row: &Row, aliases: &mut Iter<'_, String>) -> Result<T> {
        T::read(row, aliases.next().ok_or(Error::Internal)?)
    }
}

enum SortKey {
    Column(&'static Field),
    Name(Option<&'static str>),
}

impl SortKey {
    fn matches(&self, column: Option<&Field>, alias: &str) -> bool {
        match self {
            Self::Column(f) => column == Some(*f),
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
    };
    keys.write(&mut out)?;
    let computed = out.slots.iter().any(|s| s.column.is_none());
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
            .position(|key| self.key.matches(key.field, &key.alias))
            .ok_or(Error::Invalid("order by a selected group key"))
    }
}

impl<M> From<Order<M>> for ProjectionOrder<M> {
    fn from(value: Order<M>) -> Self {
        Self {
            key: SortKey::Column(value.field()),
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
    order: Vec<ProjectionOrder<M>>,
    limit: Option<u32>,
}

impl<M> Default for Options<M> {
    fn default() -> Self {
        Self {
            distinct: false,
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
    pub fn order_by(self, order: impl Into<ProjectionOrder<M>>) -> ProjectionRows<'q, M, S> {
        self.rows().order_by(order)
    }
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

    async fn read(
        &self,
        tx: &mut Transaction,
        number: u32,
        size: u32,
        options: &Options<M>,
    ) -> Result<Page<S::Output>> {
        let (mut limit, offset) = paging(number, size)?;
        if let Some(top) = options.limit {
            limit = limit.min((i64::from(top) - offset).max(0));
        }
        let query = tx.prepare(self.query)?;
        let conn = tx.connection_mut();
        let dialect = conn.dialect();
        let mut out = Outputs {
            sql: db::query(if options.distinct {
                "SELECT * FROM (SELECT DISTINCT "
            } else {
                "SELECT "
            }),
            dialect,
            names: vec![],
            slots: vec![],
            prefix: "p",
        };
        self.selection.write(&mut out)?;
        out.sql.push(" FROM ").push(ident(M::TABLE)).push(" AS q0");
        query.predicates(&mut out.sql, dialect)?;
        if options.distinct {
            out.sql.push(") AS projected");
        }
        out.order(&query, options)?;
        out.sql
            .push(" LIMIT ")
            .push_bind(limit)
            .push(" OFFSET ")
            .push_bind(offset);
        if out.sql.bind_count() > bind_limit(dialect) {
            return Err(Error::Invalid("query parameter limit"));
        }
        decode_page(out.sql.fetch_all(conn).await?, number, size, |row| {
            S::decode(row, &mut out.names.iter())
        })
    }
}

impl<M: Model, S: Projected<M>> ProjectionRows<'_, M, S> {
    /// Deduplicate just the selected values, before ordering and slicing.
    #[must_use]
    pub fn distinct(mut self) -> Self {
        self.options.distinct = true;
        self
    }
    /// Result terms come first, then the query's order, then deterministic ties.
    #[must_use]
    pub fn order_by(mut self, order: impl Into<ProjectionOrder<M>>) -> Self {
        self.options.order.push(order.into());
        self
    }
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
