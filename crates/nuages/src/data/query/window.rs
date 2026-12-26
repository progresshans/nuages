//! Rank within a filtered partition before applying a top-N limit or page.
use super::{
    Dialect, Kind, Model, Page, Projection, Selection, db, decode_page, ident, paging, relations,
};
use crate::{Error, Result, data::Transaction};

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

impl Transaction {
    pub async fn ranked_page<M: Model, S: Selection<M>, K: Selection<M>>(
        &mut self,
        window: Window<'_, M, S, K>,
        number: u32,
        size: u32,
    ) -> Result<Page<Ranked<K::Output, S::Output>>> {
        let (limit, offset) = paging(number, size)?;
        let query = self.prepare(window.projection.query)?;
        let mut keys = Vec::new();
        window.partition.fields(&mut keys)?;
        if keys.iter().any(|f| f.kind == Kind::Document) {
            return Err(Error::Invalid("JSON document partition"));
        }
        if query.order.is_empty() && window.ranking != Ranking::RowNumber {
            return Err(Error::Invalid("rank requires an order"));
        }
        let p = relations::select::<M, K>(window.partition, 0, "part")?;
        let items = relations::select::<M, S>(window.projection.selection, 0, "item")?;
        let cols = keys
            .iter()
            .map(|f| format!("q0.{}", ident(f.column)))
            .collect::<Vec<_>>();
        let function = match window.ranking {
            Ranking::RowNumber => "ROW_NUMBER",
            Ranking::Rank => "RANK",
            Ranking::DenseRank => "DENSE_RANK",
        };
        let conn = self.connection_mut();
        let dialect = conn.dialect();
        let mut sql = db::query(format!(
            "SELECT * FROM (SELECT {}, {}, q0.id AS \"$rid\", ",
            p.sql, items.sql
        ));
        if dialect == Dialect::MySql {
            sql.push("CAST(");
        }
        sql.push(format!(
            "{function}() OVER (PARTITION BY {} ORDER BY ",
            cols.join(", ")
        ));
        if window.ranking == Ranking::RowNumber {
            query.order_terms(&mut sql, dialect, 0)?;
        } else {
            query.write_order(&mut sql, dialect, 0, false)?;
        }
        sql.push(")");
        if dialect == Dialect::MySql {
            sql.push(" AS SIGNED)");
        }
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
            if key.nullable {
                sql.push(format!("CASE WHEN {name} IS NULL THEN 1 ELSE 0 END, "));
            }
            sql.push(name).push(", ");
        }
        sql.push("\"$position\", \"$rid\" LIMIT ")
            .push_bind(limit)
            .push(" OFFSET ")
            .push_bind(offset);
        decode_page(sql.fetch_all(conn).await?, number, size, |row| {
            Ok(Ranked {
                partition: p.read(row)?,
                value: items.read(row)?,
                rank: row.0.try_get("$position")?,
            })
        })
    }
}
