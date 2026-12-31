//! Subqueries carry the inner model and its filters until execution. A
//! correlation always names the immediate outer row, even when nested.
use super::*;
use crate::data::Transaction;

type Reader = fn(&'static Field) -> Result<()>;

#[derive(Clone, Copy)]
struct Pair {
    inner: &'static Field,
    op: Compare,
    outer: &'static Field,
}

impl Pair {
    fn new<P: Model, C: Model, T: Store + 'static>(
        inner: Column<C, T>,
        op: Compare,
        outer: Column<P, T>,
    ) -> Result<Self> {
        if T::KIND == Kind::Document {
            return Err(Error::Invalid("JSON document comparison"));
        }
        Ok(Self {
            inner: relations::selected(inner)?,
            op,
            outer: relations::selected(outer)?,
        })
    }
}

fn comparisons(sql: &mut Sql, dialect: Dialect, level: usize, pairs: &[Pair]) {
    for pair in pairs {
        sql.push(pair.inner.expression(dialect, level + 1))
            .push(pair.op.sql())
            .push(pair.outer.expression(dialect, level))
            .push(" AND ");
    }
}

struct PathCheck {
    validate: Reader,
    count: Option<paths::CountComparison>,
}

enum LinkKind {
    Reference {
        via: &'static Field,
        forward: bool,
        path: Option<PathCheck>,
    },
    Select {
        pairs: Arc<Vec<Pair>>,
        member: Option<Box<Pair>>,
    },
}

// Keep every nested model visible to QuerySet::all_relations. It checks direct
// access before reads and freezes match sets for same-table writes.
pub(super) struct Link {
    kind: LinkKind,
    read: Reader,
}

impl Link {
    pub(super) fn reference<C: Model>(via: &'static Field, forward: bool) -> Self {
        Self {
            kind: LinkKind::Reference {
                via,
                forward,
                path: None,
            },
            read: change::readable::<C>,
        }
    }

    pub(super) fn path(edge: paths::Edge, count: Option<paths::CountComparison>) -> Self {
        Self {
            kind: LinkKind::Reference {
                via: edge.via,
                forward: edge.forward,
                path: Some(PathCheck {
                    validate: edge.validate,
                    count,
                }),
            },
            read: edge.read,
        }
    }

    fn count(&self) -> Option<paths::CountComparison> {
        match &self.kind {
            LinkKind::Reference {
                path: Some(check), ..
            } => check.count,
            _ => None,
        }
    }

    pub(super) fn close(&self, sql: &mut Sql) {
        sql.push(")");
        if let Some(count) = self.count() {
            sql.push(count.op.sql()).push_bind(count.value);
        }
    }

    pub(super) fn open(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
        table: &str,
        child: &Expr,
    ) -> Result<()> {
        let next = level + 1;
        if let LinkKind::Select {
            member: Some(pair), ..
        } = &self.kind
        {
            sql.push(format!(
                "{} IN (SELECT {}",
                pair.outer.expression(dialect, level),
                pair.inner.expression(dialect, next)
            ));
        } else if let Some(count) = self.count() {
            sql.push("(SELECT COUNT(");
            if let Some(target) = count.distinct {
                sql.push(format!("DISTINCT q{next}.{}", ident(target.column)));
            } else {
                sql.push("*");
            }
            sql.push(")");
        } else {
            sql.push("EXISTS (SELECT 1");
        }
        sql.push(" FROM ")
            .push(ident(table))
            .push(format!(" AS q{next} WHERE "));
        match &self.kind {
            LinkKind::Reference { via, forward, path } => {
                if let Some(check) = path {
                    (check.validate)(via)?;
                    child.check_subquery(Some(self.read))?;
                }
                let field = ident(via.column);
                if *forward {
                    sql.push(format!("q{next}.id = q{level}.{field} AND "));
                } else {
                    sql.push(format!("q{next}.{field} = q{level}.id AND "));
                }
            }
            LinkKind::Select { pairs, .. } => {
                child.check_subquery(Some(self.read))?;
                comparisons(sql, dialect, level, pairs);
            }
        }
        Ok(())
    }
}

impl Expr {
    // A selected subquery may only observe readable columns of its own
    // model. In a resource's trusted visibility rule there is no storage
    // transaction to authorize arbitrary source models. Keep the existing
    // explicit relation scopes there, and reject general storage selections.
    pub(super) fn check_subquery(&self, read: Option<Reader>) -> Result<()> {
        match self {
            Self::And(a, b) | Self::Or(a, b) => {
                a.check_subquery(read)?;
                b.check_subquery(read)
            }
            Self::Not(expr) | Self::Exclude(expr) => expr.check_subquery(read),
            Self::Filters(terms) => terms.iter().try_for_each(|term| term.check_subquery(read)),
            // Path compilation checks the actual target and each intermediate
            // reference. A trusted resource scope has no such storage grants.
            Self::Path { .. } => read.map(|_| ()).ok_or(Error::Forbidden),
            Self::Related {
                link, predicate, ..
            } => match &link.kind {
                LinkKind::Select { .. } | LinkKind::Reference { path: Some(_), .. } => {
                    // Each nested selection checks its model in open(). A
                    // resource policy has no storage authorization for paths.
                    read.map(|_| ()).ok_or(Error::Forbidden)
                }
                LinkKind::Reference {
                    via,
                    forward,
                    path: None,
                } => {
                    if let Some(outer) = read {
                        let check = if *forward { outer } else { link.read };
                        check(via)?;
                    }
                    predicate.check_subquery(read.map(|_| link.read))
                }
            },
            _ => match read {
                Some(mut check) => self.visit_local(&mut check),
                None => Ok(()),
            },
        }
    }
}

impl<M> Filter<M> {
    pub(crate) fn resource_scope(self) -> Result<Self> {
        self.0.check_subquery(None)?;
        Ok(self)
    }
}

/// A typed inner query with optional comparisons to its immediate parent.
/// `exists` and `contains` ignore ordering. Scalar selections use the
/// inner order and the model's primary key as the final tie-breaker.
#[must_use]
pub struct Subquery<'q, P, C> {
    query: &'q QuerySet<C>,
    // Reusing a correlated selection for several filters or annotations
    // must not copy each comparison. Only a new branch mutates the list.
    pairs: Arc<Vec<Pair>>,
    parent: Marker<P>,
}

impl<P, C> Clone for Subquery<'_, P, C> {
    fn clone(&self) -> Self {
        Self {
            query: self.query,
            pairs: self.pairs.clone(),
            parent: PhantomData,
        }
    }
}

impl<C: Model> QuerySet<C> {
    // Validate the caller's terms before adding the transaction's mandatory
    // scope. Scope columns are allowed to be hidden from projections.
    pub(super) fn validate_child(&self) -> Result<()> {
        for filter in std::iter::once(&self.source.scope).chain(&self.source.filters) {
            filter.0.check_subquery(Some(change::readable::<C>))?;
        }
        // The transaction validates each related leaf against its actual
        // target model. Only local columns belong to the child's own mask.
        for order in &self.source.order {
            if !order.is_related() {
                change::readable::<C>(order.field())?;
            }
        }
        Ok(())
    }

    /// Reuse this query as the inner source of a storage query on `P`.
    pub fn subquery<P: Model>(&self) -> Subquery<'_, P, C> {
        Subquery {
            query: self,
            pairs: Arc::default(),
            parent: PhantomData,
        }
    }
}

impl<'q, P: Model, C: Model> Subquery<'q, P, C> {
    /// Require an inner foreign key to reference the outer row.
    pub fn related(mut self, via: Column<C, impl Relation<P> + Store + 'static>) -> Result<Self> {
        Arc::make_mut(&mut self.pairs).push(Pair {
            inner: relations::reference::<C, P>(via)?,
            op: Compare::Eq,
            outer: relations::selected(Column::<P, P::Id>::__new(P::field("id")?))?,
        });
        Ok(self)
    }

    /// Compare an inner column with an outer column of the same Rust type.
    /// Repeated comparisons are ANDed with the source's existing predicates.
    pub fn where_outer<T: Store + 'static>(
        mut self,
        inner: Column<C, T>,
        op: Compare,
        outer: Column<P, T>,
    ) -> Result<Self> {
        Arc::make_mut(&mut self.pairs).push(Pair::new(inner, op, outer)?);
        Ok(self)
    }

    fn predicate(&self, member: Option<Pair>) -> Filter<P> {
        Filter::new(Expr::Related {
            model: TypeId::of::<C>(),
            table: C::TABLE,
            link: Link {
                kind: LinkKind::Select {
                    pairs: self.pairs.clone(),
                    member: member.map(Box::new),
                },
                read: change::readable::<C>,
            },
            restriction: restriction::<C>,
            predicate: self.query.condition().0,
        })
    }

    /// Match each parent once if the subquery returns at least one row.
    pub fn exists(&self) -> Filter<P> {
        self.predicate(None)
    }

    /// SQL `outer IN (SELECT inner ...)`. SQL NULL can yield unknown, also
    /// under NOT. Use negated `exists` to match the absence of related rows.
    pub fn contains<T: Store + 'static>(
        &self,
        inner: Column<C, T>,
        outer: Column<P, T>,
    ) -> Result<Filter<P>> {
        Ok(self.predicate(Some(Pair::new(inner, Compare::Eq, outer)?)))
    }

    /// Select one non-nullable column. An empty result contributes None.
    pub fn first<T: Store + 'static>(
        &self,
        column: Column<C, T>,
    ) -> Result<ScalarSubquery<'q, P, C, T>> {
        self.first_expr(column.expr())
    }

    /// Select one nullable column. Both SQL NULL and no matching row give None.
    pub fn first_optional<T: Store + 'static>(
        &self,
        column: Column<C, Option<T>>,
    ) -> Result<ScalarSubquery<'q, P, C, T>> {
        self.first_optional_expr(column.expr())
    }

    pub fn first_expr<T: Store>(
        &self,
        value: ValueExpr<C, T>,
    ) -> Result<ScalarSubquery<'q, P, C, T>> {
        self.scalar(value.node)
    }

    pub fn first_optional_expr<T: Store>(
        &self,
        value: ValueExpr<C, Option<T>>,
    ) -> Result<ScalarSubquery<'q, P, C, T>> {
        self.scalar(value.node)
    }

    fn scalar<T: Store>(&self, node: Node) -> Result<ScalarSubquery<'q, P, C, T>> {
        // Both constructors produce Option<T>. The unwrapped type must be
        // non-nullable, including when the source is an optional literal.
        if T::NULLABLE {
            return Err(Error::Invalid("expected a non-null scalar output"));
        }
        node.visit_local(&mut change::readable::<C>)?;
        for order in &self.query.source.order {
            change::readable::<C>(order.local_field()?)?;
        }
        Ok(ScalarSubquery {
            source: self.clone(),
            node,
            output: PhantomData,
        })
    }
}

impl<P: Model, T: Store + 'static> Column<P, T> {
    /// Match this column against one column of another query.
    pub fn in_query<C: Model>(
        self,
        query: &QuerySet<C>,
        column: Column<C, T>,
    ) -> Result<Filter<P>> {
        query.subquery::<P>().contains(column, self)
    }
}

/// An optional scalar selected with [Transaction::annotate_page]. No result
/// or an SQL NULL in the selected row both decode as None.
pub struct ScalarSubquery<'q, P, C, T> {
    source: Subquery<'q, P, C>,
    node: Node,
    output: Marker<T>,
}

impl<P, C, T> Clone for ScalarSubquery<'_, P, C, T> {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            node: self.node.clone(),
            output: PhantomData,
        }
    }
}

impl<P: Model, C: Model, T: Store> ScalarSubquery<'_, P, C, T> {
    pub(super) fn select(
        &self,
        tx: &mut Transaction,
        sql: &mut Sql,
        dialect: Dialect,
    ) -> Result<()> {
        let source = self.source.query;
        let child = tx.prepare(source)?;
        source.validate_child()?;
        sql.push(", (SELECT ");
        self.node.render_read::<C>(sql, dialect, 1, T::KIND)?;
        sql.push(" FROM ")
            .push(ident(C::TABLE))
            .push(" AS q1 WHERE ");
        comparisons(sql, dialect, 0, &self.source.pairs);
        child.conditions(sql, dialect, 1)?;
        sql.push(" ORDER BY ");
        child.order_terms(sql, dialect, 1)?;
        sql.push(" LIMIT 1)");
        Ok(())
    }
}
