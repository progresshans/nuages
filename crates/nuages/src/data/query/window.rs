//! Rank within a filtered partition before applying a top-N limit or page.
use super::{
    Column, Conn, Dialect, Expr, Field, Filter, Joined, Kind, Model, ObjectId, Page, Projection,
    QuerySet, RelatedPage, Row, Selection, SortDirection, Sql, Store, db, decode_join, decode_page,
    ident, paging, relations,
};
use crate::{Error, Result, data::Transaction};

mod frames;
pub use frames::{Rows, WindowExpr, WindowFunctions, WindowRow, WindowRows};

/// RowNumber breaks ties by primary key. Rank and DenseRank preserve peers
/// unless the caller explicitly includes the key in the ordering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ranking {
    RowNumber,
    Rank,
    DenseRank,
}

pub struct Window<'q, M, S, K> {
    projection: Projection<'q, M, S>,
    partition: K,
    ranking: Ranking,
    top: Option<u32>,
}
impl<'q, M: Model, S: Selection<M>> Projection<'q, M, S> {
    /// Partitions appear in key order. Ordering an individual partition
    /// column explicitly selects its direction and NULL placement.
    /// Pass the plan to [Transaction::ranked_page] or call
    /// `.load_page(tx, number, size)` to attach collections to ranked rows.
    pub fn partition_by<K: Selection<M>>(self, keys: K, ranking: Ranking) -> Window<'q, M, S, K> {
        Window {
            projection: self,
            partition: keys,
            ranking,
            top: None,
        }
    }
}
impl<M, S, K> Window<'_, M, S, K> {
    /// Include all peers at the requested rank. With RowNumber this gives
    /// at most `limit` rows per partition.
    pub fn top(mut self, limit: u32) -> Self {
        self.top = Some(limit);
        self
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Ranked<K, V> {
    pub partition: K,
    pub value: V,
    pub rank: i64,
}

impl<'q, M: Model, S: Selection<M>, K: Selection<M>> Window<'q, M, S, K> {
    /// Load a ranked page for [RelatedPage::prefetch] or
    /// [RelatedPage::prefetch_through] on this transaction. Ranking and
    /// any top limit apply before pagination. Only the returned parents
    /// participate in the batch, even when a tie continues on the next page.
    /// The model's primary key must be selectable.
    pub async fn load_page<'t>(
        self,
        tx: &'t mut Transaction,
        number: u32,
        size: u32,
    ) -> Result<RelatedPage<'t, 'q, M, Ranked<K::Output, S::Output>>> {
        let source = self.projection.query;
        // The sort tie-breaker is already in the result. Validate it as a
        // selected column before retaining it for a relationship lookup.
        relations::selected(Column::<M, M::Id>::__new(M::field("id")?))?;
        let rows = tx
            .read_ranked(self, number, size, |raw, row| {
                Ok((M::Id::read(raw, "$rid")?, row))
            })
            .await?;
        Ok(RelatedPage::new(tx, source, rows))
    }
}

impl Transaction {
    pub async fn ranked_page<M: Model, S: Selection<M>, K: Selection<M>>(
        &mut self,
        window: Window<'_, M, S, K>,
        number: u32,
        size: u32,
    ) -> Result<Page<Ranked<K::Output, S::Output>>> {
        self.read_ranked(window, number, size, |_, row| Ok(row))
            .await
    }

    async fn read_ranked<M: Model, S: Selection<M>, K: Selection<M>, T>(
        &mut self,
        window: Window<'_, M, S, K>,
        number: u32,
        size: u32,
        finish: impl Fn(&Row, Ranked<K::Output, S::Output>) -> Result<T> + Send,
    ) -> Result<Page<T>> {
        let (limit, offset) = paging(number, size)?;
        let query = self.prepare(window.projection.query)?;
        let mut keys = Vec::new();
        window.partition.fields(&mut keys)?;
        if keys.iter().any(|f| f.kind == Kind::Document) {
            return Err(Error::Invalid("JSON document partition"));
        }
        if query.source.order.is_empty() && window.ranking != Ranking::RowNumber {
            return Err(Error::Invalid("rank requires an order"));
        }
        let p = relations::select::<M, K>(window.partition, 0, "part")?;
        let items = relations::select::<M, S>(window.projection.selection, 0, "item")?;
        let cols = keys
            .iter()
            .map(|f| format!("q0.{}", ident(f.column)))
            .collect::<Vec<_>>();
        let conn = self.connection_mut();
        let dialect = conn.dialect();
        let mut sql = db::query(format!(
            "SELECT * FROM (SELECT {}, {}, q0.id AS \"$rid\", ",
            p.sql(dialect),
            items.sql(dialect)
        ));
        query.write_rank(&mut sql, dialect, window.ranking, &cols.join(", "))?;
        sql.push(format!(" AS \"$position\" FROM {} AS q0", ident(M::TABLE)));
        query.predicates(&mut sql, dialect)?;
        sql.push(") AS ranked");
        if let Some(top) = window.top {
            sql.push(" WHERE \"$position\" <= ")
                .push_bind(i64::from(top));
        }
        sql.push(" ORDER BY ");
        for (index, key) in keys.iter().enumerate() {
            let name = ident(&format!("$part{index}"));
            query
                .partition_order(key)
                .column(&mut sql, dialect, &name, key.nullable)?;
            sql.push(", ");
        }
        sql.push("\"$position\", \"$rid\" LIMIT ")
            .push_bind(limit)
            .push(" OFFSET ")
            .push_bind(offset);
        decode_page(sql.fetch_all(conn).await?, number, size, |row| {
            finish(
                row,
                Ranked {
                    partition: p.read(row)?,
                    value: items.read(row)?,
                    rank: row.0.try_get("$position")?,
                },
            )
        })
    }
}

impl<M: Model> QuerySet<M> {
    fn partition_order(&self, key: &Field) -> SortDirection {
        for term in &self.source.order {
            if term.is_related() {
                continue;
            }
            if term.field() == key {
                return term.direction();
            }
            if term.field().kind.is_key() {
                break;
            }
        }
        SortDirection::ASC
    }

    pub(super) fn write_rank(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        ranking: Ranking,
        partition: &str,
    ) -> Result<()> {
        let function = match ranking {
            Ranking::RowNumber => "ROW_NUMBER",
            Ranking::Rank => "RANK",
            Ranking::DenseRank => "DENSE_RANK",
        };
        if dialect == Dialect::MySql {
            sql.push("CAST(");
        }
        sql.push(format!(
            "{function}() OVER (PARTITION BY {} ORDER BY ",
            partition
        ));
        if ranking == Ranking::RowNumber {
            self.order_terms(sql, dialect, 0)?;
        } else {
            self.write_order(sql, dialect, 0, false)?;
        }
        sql.push(")");
        if dialect == Dialect::MySql {
            sql.push(" AS SIGNED)");
        }
        Ok(())
    }

    // Both ranked previews and aggregate groups use this typed edge's
    // already authorized parent keys on the original scoped query.
    pub(crate) fn for_parent_keys(&self, via: &'static Field, keys: &[ObjectId]) -> Self {
        self.refine(Filter::new(Expr::In(
            via,
            keys.iter().copied().map(ObjectId::scalar).collect(),
        )))
    }

    // A mounted resource can project only fully authorized rows. If a Rust
    // row rule controls eligibility, stream ordered candidates and let that
    // rule choose each group's first page before discarding its lookahead.
    pub(crate) async fn parent_rows(
        &self,
        conn: &mut Conn,
        via: &'static Field,
        keys: &[ObjectId],
        joins: &[(&Field, &str)],
        size: Option<u32>,
        mut visit: impl FnMut(Joined<M>) -> Result<()>,
    ) -> Result<()> {
        let dialect = conn.dialect();
        let query = self.for_parent_keys(via, keys);
        let mut sql = query.row_selection(dialect, M::FIELDS.iter(), joins, size.map(|_| via))?;
        if let Some(size) = size {
            sql.push(r#") AS ranked WHERE "$position" <= "#)
                .push_bind(paging(1, size)?.0)
                .push(r#" ORDER BY "$position""#);
        } else {
            query.order(&mut sql, dialect)?;
        }
        sql.stream(
            conn,
            |row| decode_join(&Row(row), joins),
            |item| std::future::ready(visit(item)),
        )
        .await?;
        Ok(())
    }
}
