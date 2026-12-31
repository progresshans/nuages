//! Bind bare paths only within one positive boolean expression. Each call to
//! filter, explicit collection quantifier, negation or nested query has its
//! own bindings. No collection joins escape into the parent SELECT.
use super::{Edge, Expr, Scalar, Scope};
use crate::{
    Result,
    data::query::{ident, predicate},
    db::{Dialect, Statement},
};

struct Step<'a> {
    parent: usize,
    edge: &'a Edge,
    joined: bool,
}

#[derive(Default)]
struct Bindings<'a> {
    steps: Vec<Step<'a>>,
    preserve_missing: bool,
    local_terms: bool,
}

fn matches_null(test: &Expr) -> bool {
    matches!(test, Expr::Eq(_, Scalar::Null))
}

impl<'a> Bindings<'a> {
    // Alias zero represents the outer row. A shared suffix always has a
    // shared parent, including the two edges of a through relationship.
    fn lookup(&self, parent: usize, edge: &Edge) -> Option<usize> {
        self.steps.iter().position(|step| {
            step.parent == parent
                && step.edge.declaration == edge.declaration
                && step.edge.forward == edge.forward
                && step.edge.model == edge.model
                && step.edge.via == edge.via
        })
    }

    fn collect(&mut self, expr: &'a Expr) -> Result<()> {
        match expr {
            Expr::And(left, right) | Expr::Or(left, right) => {
                self.preserve_missing |= matches!(expr, Expr::Or(..));
                self.collect(left)?;
                self.collect(right)?;
            }
            Expr::Path { edges, test } => {
                let nullable = matches_null(test);
                self.preserve_missing |= nullable;
                let mut parent = 0;
                for edge in edges {
                    (edge.validate)(edge.via)?;
                    if let Some(index) = self.lookup(parent, edge) {
                        self.steps[index].joined = true;
                        parent = index + 1;
                    } else {
                        self.steps.push(Step {
                            parent,
                            edge,
                            joined: nullable,
                        });
                        parent = self.steps.len();
                    }
                }
                if let Some(last) = edges.last() {
                    test.check_subquery(Some(last.read))?;
                }
            }
            // Explicit quantifiers and subqueries do not contribute their
            // own bindings. An outer-row term may have SQL UNKNOWN truth.
            _ => self.local_terms = true,
        }
        Ok(())
    }

    fn condition(
        &self,
        sql: &mut Statement,
        dialect: Dialect,
        org: Option<Scope>,
        expr: &Expr,
        root: usize,
        nested: bool,
    ) -> Result<()> {
        // The caller of render already enclosed the root. Keep exactly
        // one pair per expression without a shared binding. The SQL and
        // its bound values identify an existing cursor's selection.
        let group = nested && matches!(expr, Expr::And(..) | Expr::Or(..) | Expr::Path { .. });
        if group {
            sql.push("(");
        }
        match expr {
            Expr::And(left, right) | Expr::Or(left, right) => {
                self.condition(sql, dialect, org, left, root, true)?;
                sql.push(if matches!(expr, Expr::And(..)) {
                    " AND "
                } else {
                    " OR "
                });
                self.condition(sql, dialect, org, right, root, true)?;
            }
            Expr::Path { edges, test } => {
                let mut parent = 0;
                let mut rest = edges.as_slice();
                while let Some((edge, tail)) = rest.split_first()
                    && let Some(index) = self.lookup(parent, edge)
                    && self.steps[index].joined
                {
                    parent = index + 1;
                    rest = tail;
                }
                let mut level = root + parent;
                // A missing parent cannot satisfy a predicate such as
                // child.tags.count().eq(0), even under an outer join.
                let guard =
                    self.preserve_missing && parent != 0 && rest.is_empty() && !matches_null(test);
                if guard {
                    sql.push(format!("(q{level}.id IS NOT NULL AND "));
                }
                // One-off paths stay independent indexed existence probes.
                for (i, edge) in rest.iter().enumerate() {
                    if i > 0 {
                        sql.push("(");
                    }
                    let next = level + 1;
                    sql.push(format!(
                        "EXISTS (SELECT 1 FROM {} AS q{next} WHERE ",
                        ident(edge.table)
                    ));
                    edge.link(sql, dialect, org, level, next)?;
                    sql.push(" AND ");
                    level = next;
                }
                predicate(sql, dialect, org, test, level)?;
                if self.local_terms && parent != 0 && rest.is_empty() {
                    // A related test means "a matching child exists". A
                    // child's UNKNOWN is a non-match, unlike a local NULL.
                    sql.push(" IS TRUE");
                }
                for i in 0..rest.len() {
                    sql.push(if i == 0 { ")" } else { "))" });
                }
                if guard {
                    sql.push(")");
                }
            }
            _ => predicate(sql, dialect, org, expr, root)?,
        }
        if group {
            sql.push(")");
        }
        Ok(())
    }
}

pub(in crate::data::query) fn render(
    sql: &mut Statement,
    dialect: Dialect,
    org: Option<Scope>,
    expr: &Expr,
    root: usize,
) -> Result<()> {
    let mut plan = Bindings::default();
    plan.collect(expr)?;
    let joined = plan
        .steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.joined);
    let Some((first, anchor)) = joined.clone().next() else {
        return plan.condition(sql, dialect, org, expr, root, false);
    };

    if plan.local_terms {
        // TRUE IN preserves UNKNOWN when a parent comparison is NULL
        // and no other child makes the condition TRUE. EXISTS would
        // give FALSE instead, changing a surrounding SQL NOT.
        sql.push("TRUE IN (SELECT ");
        plan.condition(sql, dialect, org, expr, root, true)?;
        sql.push(" FROM ");
    } else {
        sql.push("EXISTS (SELECT 1 FROM ");
    }
    if plan.preserve_missing {
        // A missing path can satisfy IS NULL or another arm of an OR.
        // Seed one row even when the first relation is absent.
        sql.push("(SELECT 1 AS seed) AS root_row");
        for (i, step) in joined {
            step.edge
                .left_join(sql, dialect, org, root + step.parent, root + i + 1)?;
        }
    } else {
        // Every binding in a positive conjunction is required.
        let level = root + first + 1;
        sql.push(format!("{} AS q{level}", ident(anchor.edge.table)));
        for (i, step) in joined.skip(1) {
            let alias = root + i + 1;
            sql.push(format!(" JOIN {} AS q{alias} ON ", ident(step.edge.table)));
            step.edge
                .link(sql, dialect, org, root + step.parent, alias)?;
        }
        sql.push(" WHERE ");
        anchor.edge.link(sql, dialect, org, root, level)?;
    }
    if !plan.local_terms {
        sql.push(if plan.preserve_missing {
            " WHERE "
        } else {
            " AND "
        });
        plan.condition(sql, dialect, org, expr, root, true)?;
    }
    sql.push(")");
    Ok(())
}
