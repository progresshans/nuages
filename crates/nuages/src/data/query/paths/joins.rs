//! Forward scalar paths share aliases for common prefixes. A path only
//! touches directly readable models, and never broadens the source rows.
use super::{Edge, Scope};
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
            if !edge.forward {
                return Err(Error::Invalid("a scalar path needs a to-one relationship"));
            }
            (edge.validate)(edge.via)?;
            if !self.access.direct.contains(&edge.model) {
                return Err(Error::Forbidden);
            }
            let existing = self.edges.iter().position(|(source, join)| {
                *source == parent && join.model == edge.model && join.via == edge.via
            });
            parent = if let Some(index) = existing {
                index + 1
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
            let level = index + 1;
            sql.push(format!(
                " LEFT JOIN {} AS q{level} ON q{level}.id = q{parent}.{}",
                ident(edge.table),
                ident(edge.via.column),
            ));
            // The target scope stays in ON. In WHERE it would remove
            // parents with an absent or out-of-scope reference.
            if let Some((field, key)) = (edge.restriction)(organization)? {
                sql.push(format!(" AND q{level}.{} = ", ident(field.column)));
                bind_key(sql, key, dialect, field.native);
            }
        }
        Ok(())
    }
}
