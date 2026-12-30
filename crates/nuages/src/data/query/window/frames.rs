//! One scoped input row per result. Compute before LIMIT/OFFSET, including
//! neighbours outside the page. Only rank and dense rank omit the implicit
//! primary-key tie breaker when comparing peers.
use super::super::{
    Column, Measure, Node, Ordered, Store, ValueExpr,
    aggregate::{AggregateInput, Term, check_binds},
    change::readable,
};
use super::*;
use std::{collections::BTreeSet, slice::Iter};

/// A physical SQL ROWS frame. Offsets count rows, not elapsed time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rows {
    before: Option<u32>,
    after: Option<u32>,
}

impl Rows {
    /// From the start of the partition through the current row.
    pub const fn running() -> Self {
        Self {
            before: None,
            after: Some(0),
        }
    }

    /// The current row and up to `count` previous rows.
    pub const fn preceding(count: u32) -> Self {
        Self::between(count, 0)
    }

    /// The current row and up to `before` previous and `after` following rows.
    pub const fn between(before: u32, after: u32) -> Self {
        Self {
            before: Some(before),
            after: Some(after),
        }
    }

    /// All rows of the partition, including rows on other pages.
    pub const fn all() -> Self {
        Self {
            before: None,
            after: None,
        }
    }

    fn write(self, sql: &mut Sql) {
        let bound = |sql: &mut Sql, count: Option<u32>, side: &str| match count {
            None => {
                sql.push("UNBOUNDED ").push(side);
            }
            Some(0) => {
                sql.push("CURRENT ROW");
            }
            Some(n) => {
                sql.push(n.to_string()).push(" ").push(side);
            }
        };
        sql.push(" ROWS BETWEEN ");
        bound(sql, self.before, "PRECEDING");
        sql.push(" AND ");
        bound(sql, self.after, "FOLLOWING");
    }
}

enum Function<M> {
    Reduce(Term<M>, Rows),
    Offset {
        node: Node,
        kind: Kind,
        lead: bool,
        offset: u32,
    },
}

/// A typed result of a framed measure or a neighbouring row.
pub struct WindowExpr<M, T> {
    function: Function<M>,
    read: fn(&Row, &str) -> Result<T>,
}

impl<M: Model, T, I: Into<AggregateInput<M>>> Measure<M, T, I> {
    /// Apply this measure within each frame. Conditional measures keep their
    /// predicates. DISTINCT window aggregates are unsupported.
    pub fn over(self, frame: Rows) -> WindowExpr<M, T> {
        WindowExpr {
            function: Function::Reduce(
                Term {
                    input: self.input.into(),
                    spec: self.spec,
                },
                frame,
            ),
            read: self.read,
        }
    }
}

impl<M: Model, T: Ordered + 'static> Column<M, T> {
    /// The value `offset` rows earlier, or None at a boundary or SQL NULL.
    pub fn lag(self, offset: u32) -> WindowExpr<M, Option<T::Bound>> {
        self.expr().lag(offset)
    }
    /// The value `offset` rows later, or None at a boundary or SQL NULL.
    pub fn lead(self, offset: u32) -> WindowExpr<M, Option<T::Bound>> {
        self.expr().lead(offset)
    }
}

impl<M: Model, T: Ordered> ValueExpr<M, T> {
    fn neighbour(self, offset: u32, lead: bool) -> WindowExpr<M, Option<T::Bound>> {
        WindowExpr {
            function: Function::Offset {
                node: self.node,
                kind: T::KIND,
                lead,
                offset,
            },
            read: Option::<T::Bound>::read,
        }
    }

    /// Evaluate the expression on the row `offset` positions before this one.
    pub fn lag(self, offset: u32) -> WindowExpr<M, Option<T::Bound>> {
        self.neighbour(offset, false)
    }
    /// Evaluate the expression on the row `offset` positions after this one.
    pub fn lead(self, offset: u32) -> WindowExpr<M, Option<T::Bound>> {
        self.neighbour(offset, true)
    }
}

#[doc(hidden)]
pub struct WindowSql<'a, M> {
    query: &'a QuerySet<M>,
    dialect: Dialect,
    partition: &'a str,
    sql: &'a mut Sql,
    aliases: Vec<String>,
    names: BTreeSet<String>,
}

impl<M: Model> WindowSql<'_, M> {
    fn alias(&mut self, alias: String) -> Result<()> {
        if !self.names.insert(alias.to_ascii_lowercase()) {
            return Err(Error::Invalid("duplicate window alias"));
        }
        self.sql.push(" AS ").push(ident(&alias));
        self.aliases.push(alias);
        Ok(())
    }
}

mod sealed {
    pub trait Sealed {}
}

/// A framed measure, neighbour, ranking, or tuple of these. Every function
/// receives the same filtered partition and query order.
pub trait WindowFunctions<M: Model>: sealed::Sealed + Send + Sync {
    type Output: Send;
    #[doc(hidden)]
    fn write(&self, list: &mut WindowSql<'_, M>) -> Result<()>;
    #[doc(hidden)]
    fn read(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output>;
}

impl sealed::Sealed for Ranking {}
impl<M: Model> WindowFunctions<M> for Ranking {
    type Output = i64;
    fn write(&self, list: &mut WindowSql<'_, M>) -> Result<()> {
        if list.query.source.order.is_empty() && *self != Ranking::RowNumber {
            return Err(Error::Invalid("rank requires an order"));
        }
        list.sql.push(", ");
        list.query
            .write_rank(list.sql, list.dialect, *self, list.partition)?;
        list.alias(format!("$rank{}", list.aliases.len()))
    }
    fn read(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<i64> {
        i64::read(row, aliases.next().ok_or(Error::Internal)?)
    }
}

impl<M, T> sealed::Sealed for WindowExpr<M, T> {}
impl<M: Model, T: Send> WindowFunctions<M> for WindowExpr<M, T> {
    type Output = T;
    fn write(&self, list: &mut WindowSql<'_, M>) -> Result<()> {
        let over = |sql: &mut Sql, frame: Option<Rows>| {
            sql.push(" OVER (PARTITION BY ")
                .push(list.partition)
                .push(" ORDER BY ");
            list.query.order_terms(sql, list.dialect, 0)?;
            if let Some(rows) = frame {
                rows.write(sql);
            }
            sql.push(")");
            Ok(())
        };
        list.sql.push(", ");
        let position = list.aliases.len();
        let alias = match &self.function {
            Function::Reduce(term, frame) => {
                term.project_window(list.sql, list.dialect, |sql| over(sql, Some(*frame)))?;
                term.spec.name(position)?
            }
            Function::Offset {
                node,
                kind,
                lead,
                offset,
            } => {
                if list.dialect == Dialect::Postgres && *offset > i32::MAX as u32 {
                    return Err(Error::Invalid("PostgreSQL window offset"));
                }
                list.sql.push(if *lead { "LEAD(" } else { "LAG(" });
                node.render_read::<M>(list.sql, list.dialect, 0, *kind)?;
                list.sql.push(format!(", {offset})"));
                over(list.sql, None)?;
                format!("$offset{position}")
            }
        };
        list.alias(alias)
    }

    fn read(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<T> {
        (self.read)(row, aliases.next().ok_or(Error::Internal)?)
    }
}

macro_rules! windows {
    ($($t:ident:$index:tt),+) => {
        impl<$($t: sealed::Sealed),+> sealed::Sealed for ($($t,)+) {}
        impl<M: Model, $($t: WindowFunctions<M>),+> WindowFunctions<M> for ($($t,)+) {
            type Output = ($($t::Output,)+);
            fn write(&self, list: &mut WindowSql<'_, M>) -> Result<()> {
                $(self.$index.write(list)?;)+
                Ok(())
            }
            fn read(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output> {
                Ok(($(self.$index.read(row, aliases)?,)+))
            }
        }
    };
}
windows!(A:0);
windows!(A:0,B:1);
windows!(A:0,B:1,C:2);
windows!(A:0,B:1,C:2,D:3);
windows!(A:0,B:1,C:2,D:3,E:4);
windows!(A:0,B:1,C:2,D:3,E:4,F:5);
windows!(A:0,B:1,C:2,D:3,E:4,F:5,G:6);
windows!(A:0,B:1,C:2,D:3,E:4,F:5,G:6,H:7);

/// A selected row with the requested window results in declaration order.
#[derive(Debug, PartialEq, Eq)]
pub struct WindowRow<K, V, W> {
    pub partition: K,
    pub value: V,
    pub computed: W,
}

pub struct WindowRows<'q, M, S, K, W> {
    projection: Projection<'q, M, S>,
    partition: K,
    functions: W,
}

impl<'q, M: Model, S: Selection<M>> Projection<'q, M, S> {
    /// Compute multiple results over the same partition. The query's primary
    /// key resolves ties for physical positions but not rank peers.
    #[must_use]
    pub fn window_by<K: Selection<M>, W: WindowFunctions<M>>(
        self,
        partition: K,
        functions: W,
    ) -> WindowRows<'q, M, S, K, W> {
        WindowRows {
            projection: self,
            partition,
            functions,
        }
    }
}

struct Outputs<K, V> {
    keys: relations::Selected<K>,
    items: relations::Selected<V>,
    aliases: Vec<String>,
}

impl<K, V> Outputs<K, V> {
    fn decode<M: Model, W: WindowFunctions<M>>(
        &self,
        row: &Row,
        functions: &W,
    ) -> Result<WindowRow<K, V, W::Output>> {
        Ok(WindowRow {
            partition: self.keys.read(row)?,
            value: self.items.read(row)?,
            computed: functions.read(row, &mut self.aliases.iter())?,
        })
    }
}

impl<M: Model, S: Selection<M>, K: Selection<M>, W: WindowFunctions<M>> WindowRows<'_, M, S, K, W> {
    fn compile(
        &self,
        tx: &mut Transaction,
        page: Option<(i64, i64)>,
    ) -> Result<(Sql, Outputs<K::Output, S::Output>)> {
        let query = tx.prepare(self.projection.query)?;
        let dialect = tx.connection_mut().dialect();
        let mut fields = Vec::new();
        self.partition.fields(&mut fields)?;
        if fields.iter().any(|key| key.kind == Kind::Document) {
            return Err(Error::Invalid("JSON document partition"));
        }
        for order in &query.source.order {
            readable::<M>(order.local_field()?)?;
        }
        let partition = fields
            .iter()
            .map(|f| format!("q0.{}", ident(f.column)))
            .collect::<Vec<_>>();
        let keys = relations::select::<M, K>(self.partition, 0, "part")?;
        let items = relations::select::<M, S>(self.projection.selection, 0, "item")?;
        let mut sql = db::query(format!(
            "SELECT {}, {}",
            keys.sql(dialect),
            items.sql(dialect)
        ));
        let aliases = {
            let mut list = WindowSql {
                query: &query,
                dialect,
                partition: &partition.join(", "),
                sql: &mut sql,
                aliases: vec![],
                names: BTreeSet::new(),
            };
            self.functions.write(&mut list)?;
            list.aliases
        };
        sql.push(format!(" FROM {} AS q0", ident(M::TABLE)));
        query.predicates(&mut sql, dialect)?;
        sql.push(" ORDER BY ");
        for (field, column) in fields.iter().zip(&partition) {
            query
                .partition_order(field)
                .column(&mut sql, dialect, column, field.nullable)?;
            sql.push(", ");
        }
        query.order_terms(&mut sql, dialect, 0)?;
        if let Some((limit, offset)) = page {
            sql.push(" LIMIT ")
                .push_bind(limit)
                .push(" OFFSET ")
                .push_bind(offset);
        }
        check_binds(&sql, dialect)?;
        Ok((
            sql,
            Outputs {
                keys,
                items,
                aliases,
            },
        ))
    }

    /// Page the completed windows. An offset never resets a running total.
    pub async fn page(
        &self,
        tx: &mut Transaction,
        number: u32,
        size: u32,
    ) -> Result<Page<WindowRow<K::Output, S::Output, W::Output>>> {
        let (sql, output) = self.compile(tx, Some(paging(number, size)?))?;
        decode_page(
            sql.fetch_all(tx.connection_mut()).await?,
            number,
            size,
            |row| output.decode::<M, W>(row, &self.functions),
        )
    }

    /// Decode and visit one result at a time, using the transaction's deadline.
    pub async fn stream<F: Future<Output = Result<()>>>(
        &self,
        tx: &mut Transaction,
        visit: impl FnMut(WindowRow<K::Output, S::Output, W::Output>) -> F,
    ) -> Result<u64> {
        let (sql, output) = self.compile(tx, None)?;
        sql.stream(
            tx.connection_mut(),
            |row| output.decode::<M, W>(&Row(row), &self.functions),
            visit,
        )
        .await
    }
}
