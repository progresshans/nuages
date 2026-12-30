//! A compound read keeps its operands as typed plans until execution.
//! Each source is prepared in the caller's transaction, including its scope.
use super::*;

#[derive(Clone, Copy)]
enum Operation {
    Union,
    UnionAll,
    Intersection,
    Difference,
}

impl Operation {
    // INTERSECT and EXCEPT arrived in MySQL 8.0.31. Older supported
    // servers have null-safe equality, which gives the same set semantics
    // for rows containing NULL without a version probe per query.
    fn uses_membership(self, dialect: Dialect) -> bool {
        dialect == Dialect::MySql && matches!(self, Self::Intersection | Self::Difference)
    }

    fn sql(self) -> &'static str {
        match self {
            Self::Union => " UNION ",
            Self::UnionAll => " UNION ALL ",
            Self::Intersection => " INTERSECT ",
            Self::Difference => " EXCEPT ",
        }
    }
}

// Erase the model only after checking the complete result type (including
// key targets and nullability). No branch stores a connection or result rows.
trait Member: Send + Sync {
    fn append(&self, tx: &mut Transaction, sql: Sql) -> Result<Outputs>;
}

impl<M: Model, S: Projected<M>> Member for Projection<'_, M, S> {
    fn append(&self, tx: &mut Transaction, mut sql: Sql) -> Result<Outputs> {
        let query = tx.prepare(self.query)?;
        sql.push("SELECT ");
        let mut out =
            Outputs::write_columns::<M, S>(&self.selection, tx.connection_mut().dialect(), sql)?;
        if out.slots.iter().any(|slot| slot.kind == Kind::Document) {
            return Err(Error::Invalid("JSON document set operation"));
        }
        out.source(&query)?;
        Ok(out)
    }
}

/// A left-to-right combination of projections with the same Rust output.
/// Order the combined rows by fields of the first projection. Individual
/// input ordering does not affect membership or the final sort order.
#[must_use]
pub struct SetQuery<'q, M, S> {
    first: Projection<'q, M, S>,
    rest: Vec<(Operation, Box<dyn Member + 'q>)>,
    options: Options<M>,
}

macro_rules! combine {
    ($name:ident, $operation:ident, $doc:literal) => {
        impl<'q, M: Model, S: Projected<M>> Projection<'q, M, S> {
            #[doc = $doc]
            pub fn $name<N: Model, T: Projected<N, Output = S::Output> + 'q>(
                self,
                other: Projection<'q, N, T>,
            ) -> SetQuery<'q, M, S> {
                SetQuery {
                    first: self,
                    rest: vec![(Operation::$operation, Box::new(other))],
                    // Break ties by the selected tuple only. A hidden key
                    // would change membership for UNION/INTERSECT/EXCEPT.
                    options: Options {
                        distinct: true,
                        ..Options::default()
                    },
                }
            }
        }

        impl<'q, M: Model, S: Projected<M>> SetQuery<'q, M, S> {
            #[doc = $doc]
            pub fn $name<N: Model, T: Projected<N, Output = S::Output> + 'q>(
                mut self,
                other: Projection<'q, N, T>,
            ) -> Self {
                self.rest.push((Operation::$operation, Box::new(other)));
                self
            }
        }
    };
}
combine!(union, Union, "Distinct rows from either input.");
combine!(
    union_all,
    UnionAll,
    "All rows from both inputs, retaining duplicates."
);
combine!(
    intersection,
    Intersection,
    "Distinct rows common to both inputs."
);
combine!(
    difference,
    Difference,
    "Distinct left rows absent from the right input."
);

impl<M: Model, S: Projected<M>> SetQuery<'_, M, S> {
    crate::data::order_methods!(ProjectionOrder<M>, options);
    crate::data::sort_selectors!(pub for M => Self,ProjectionOrder<M>);

    /// Cap the final combined result across all pages.
    pub fn limit(mut self, count: u32) -> Self {
        self.options.limit = Some(count);
        self
    }

    fn combined(&self, tx: &mut Transaction, mut sql: Sql) -> Result<Outputs> {
        // Wrapping the previous operation makes a.union(b).intersection(c)
        // mean (a UNION b) INTERSECT c even on servers with other precedence.
        let dialect = tx.connection_mut().dialect();
        for (operation, _) in self.rest.iter().rev() {
            sql.push("SELECT * FROM (");
            if operation.uses_membership(dialect) {
                sql.push("SELECT DISTINCT lhs.* FROM (");
            }
        }
        let mut out = self.first.append(tx, sql)?;
        for (i, (operation, branch)) in self.rest.iter().enumerate() {
            if operation.uses_membership(dialect) {
                out.sql.push(") AS lhs WHERE ");
                if matches!(operation, Operation::Difference) {
                    out.sql.push("NOT ");
                }
                out.sql.push("EXISTS (SELECT 1 FROM (");
                let next = branch.append(tx, out.sql)?;
                out.sql = next.sql;
                out.sql.push(") AS rhs WHERE ");
                for (index, (left, right)) in out.names.iter().zip(&next.names).enumerate() {
                    if index != 0 {
                        out.sql.push(" AND ");
                    }
                    out.sql
                        .push("lhs.")
                        .push(ident(left))
                        .push(" <=> rhs.")
                        .push(ident(right));
                }
                out.sql.push(")");
            } else {
                out.sql.push(operation.sql());
                out.sql = branch.append(tx, out.sql)?.sql;
            }
            out.sql.push(format!(") AS combined{i}"));
        }
        Ok(out)
    }

    fn plan(&self, tx: &mut Transaction, page: Option<(i64, i64)>) -> Result<Outputs> {
        let mut out = self.combined(tx, db::query(""))?;
        out.order(None, &self.options)?;
        out.finish(page, self.options.limit)
    }

    fn scalar(&self, tx: &mut Transaction, prefix: &'static str) -> Result<Outputs> {
        let mut out = self.combined(tx, db::query(prefix))?;
        out.selected_order(None, &self.options)?;
        out.sql.push(") AS set_rows");
        Ok(out)
    }

    /// Count result rows, including duplicates retained by union_all.
    pub async fn count(&self, tx: &mut Transaction) -> Result<i64> {
        let out = self.scalar(tx, "SELECT COUNT(*) FROM (")?;
        out.check_binds()?;
        let count = out
            .sql
            .scalar::<i64>()
            .fetch_one(tx.connection_mut())
            .await?;
        Ok(self
            .options
            .limit
            .map_or(count, |limit| count.min(i64::from(limit))))
    }

    pub async fn exists(&self, tx: &mut Transaction) -> Result<bool> {
        let mut out = self.scalar(tx, "SELECT 1 FROM (")?;
        out.sql
            .push(" LIMIT ")
            .push_bind(i64::from(self.options.limit.unwrap_or(1).min(1)));
        out.check_binds()?;
        Ok(out.sql.fetch_optional(tx.connection_mut()).await?.is_some())
    }

    pub async fn page(
        &self,
        tx: &mut Transaction,
        number: u32,
        size: u32,
    ) -> Result<Page<S::Output>> {
        self.plan(tx, Some(paging(number, size)?))?
            .page::<M, S>(tx.connection_mut(), number, size)
            .await
    }

    /// Collect the final ordered rows after the database combines the projections.
    pub async fn all(&self, tx: &mut Transaction) -> Result<Vec<S::Output>> {
        self.plan(tx, None)?
            .collect::<M, S>(tx.connection_mut())
            .await
    }

    /// Stream the final ordered result without collecting a client-side set.
    pub async fn stream<F: Future<Output = Result<()>>>(
        &self,
        tx: &mut Transaction,
        visit: impl FnMut(S::Output) -> F,
    ) -> Result<u64> {
        self.plan(tx, None)?
            .stream::<M, S, _>(tx.connection_mut(), visit)
            .await
    }

    pub fn preview_stream(&self, tx: &mut Transaction) -> Result<SqlPreview> {
        self.plan(tx, None)?.preview()
    }

    /// Explain the final [Self::stream] statement, including result ordering.
    pub async fn explain_stream(&self, tx: &mut Transaction) -> Result<QueryPlan> {
        self.plan(tx, None)?.sql.explain(tx.connection_mut()).await
    }
}
