//! Forward scalar paths share aliases for common prefixes. A path only
//! touches directly readable models, and never broadens the source rows.
use super::{Aliases, Edge, Scope};
use crate::{
    Error, Result,
    app::ModelAccess,
    data::query::{bind_key, ident},
    db::{Dialect, Statement},
};
use std::sync::Arc;

pub(in crate::data) struct ScalarJoins {
    access: Arc<ModelAccess>,
    edges: Vec<(usize, Edge)>,
}

impl Aliases for ScalarJoins {
    fn lookup(&self, parent: usize, edge: Edge) -> Option<usize> {
        self.edges
            .iter()
            .position(|(source, join)| {
                *source == parent
                    && join.model == edge.model
                    && join.via == edge.via
                    && join.forward == edge.forward
            })
            .map(|index| index + 1)
    }
}

impl ScalarJoins {
    pub(in crate::data) fn new(access: Arc<ModelAccess>) -> Self {
        Self {
            access,
            edges: Vec::new(),
        }
    }

    /// q0 is the caller's original source. Two references to the same
    /// model share an alias only if their parent and FK also agree.
    pub(in crate::data) fn resolve(&mut self, path: &[Edge]) -> Result<usize> {
        let mut parent = 0;
        for &edge in path {
            if !edge.single {
                return Err(Error::Invalid("a scalar path needs a to-one relationship"));
            }
            (edge.validate)(edge.via)?;
            if !self.access.direct.contains(&edge.model) {
                return Err(Error::Forbidden);
            }
            parent = if let Some(level) = self.lookup(parent, edge) {
                level
            } else {
                self.edges.push((parent, edge));
                self.edges.len()
            };
        }
        Ok(parent)
    }

    pub(in crate::data) fn write(
        &self,
        sql: &mut Statement,
        dialect: Dialect,
        organization: Option<Scope>,
    ) -> Result<()> {
        for (index, (parent, edge)) in self.edges.iter().enumerate() {
            edge.left_join(sql, dialect, organization, *parent, index + 1)?;
        }
        Ok(())
    }
}

impl Edge {
    pub(super) fn left_join(
        self,
        sql: &mut Statement,
        dialect: Dialect,
        organization: Option<Scope>,
        parent: usize,
        level: usize,
    ) -> Result<()> {
        sql.push(format!(" LEFT JOIN {} AS q{level} ON ", ident(self.table)));
        self.link(sql, dialect, organization, parent, level)
    }

    pub(super) fn link(
        self,
        sql: &mut Statement,
        dialect: Dialect,
        organization: Option<Scope>,
        parent: usize,
        level: usize,
    ) -> Result<()> {
        let column = ident(self.via.column);
        if self.forward {
            sql.push(format!("q{level}.id = q{parent}.{column}"));
        } else {
            sql.push(format!("q{level}.{column} = q{parent}.id"));
        }
        // The target scope stays in ON. In WHERE it would remove
        // parents with an absent or out-of-scope reference.
        self.restrict(sql, dialect, organization, level)
    }

    pub(super) fn restrict(
        self,
        sql: &mut Statement,
        dialect: Dialect,
        organization: Option<Scope>,
        level: usize,
    ) -> Result<()> {
        if let Some((field, key)) = (self.restriction)(organization)? {
            sql.push(format!(" AND q{level}.{} = ", ident(field.column)));
            bind_key(sql, key, dialect, field.native);
        }
        Ok(())
    }
}
