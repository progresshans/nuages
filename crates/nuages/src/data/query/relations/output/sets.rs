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
    /// Append a result order using a column or named expression selected first.
    pub fn order_by(mut self, order: impl Into<ProjectionOrder<M>>) -> Self {
        self.options.order.push(order.into());
        self
    }

    /// Cap the final combined result across all pages.
    pub fn limit(mut self, count: u32) -> Self {
        self.options.limit = Some(count);
        self
    }

    fn plan(&self, tx: &mut Transaction, page: Option<(i64, i64)>) -> Result<Outputs> {
        // Wrapping the previous operation makes a.union(b).intersection(c)
        // mean (a UNION b) INTERSECT c even on servers with other precedence.
        let mut sql = db::query("");
        for _ in &self.rest {
            sql.push("SELECT * FROM (");
        }
        let mut out = self.first.append(tx, sql)?;
        for (i, (operation, branch)) in self.rest.iter().enumerate() {
            out.sql.push(operation.sql());
            let next = branch.append(tx, out.sql)?;
            out.sql = next.sql;
            out.sql.push(format!(") AS combined{i}"));
        }
        out.order(None, &self.options)?;
        out.finish(page, self.options.limit)
    }

    pub async fn page(
        &self,
        tx: &mut Transaction,
        number: u32,
        size: u32,
    ) -> Result<Page<S::Output>> {
        self.plan(tx, Some(paging(number, size)?))?
            .page::<M, S>(tx, number, size)
            .await
    }

    /// Stream the final ordered result without collecting a client-side set.
    pub async fn stream<F: Future<Output = Result<()>>>(
        &self,
        tx: &mut Transaction,
        visit: impl FnMut(S::Output) -> F,
    ) -> Result<u64> {
        self.plan(tx, None)?.stream::<M, S, _>(tx, visit).await
    }

    pub fn preview_stream(&self, tx: &mut Transaction) -> Result<SqlPreview> {
        self.plan(tx, None)?.preview()
    }
}
