//! All fields in one statement share one UTC instant. Adjacent groups and
//! bind-limit chunks in the same batch reuse it too. A MySQL conflict retry
//! starts a new write after reacquiring its row locks.
use super::{Assignment, Dialect, Model, Node, PhantomData, Result, Sql, Store, bind, ident};
use crate::data::{AutoTimestamp, UtcDateTime};

#[derive(Clone, Copy)]
pub(in crate::data) struct WriteTime(Option<UtcDateTime>);

impl WriteTime {
    pub(in crate::data) fn creation<M: Model>() -> Result<Self> {
        Ok(Self(
            M::FIELDS
                .iter()
                .any(|f| f.timestamp.is_some())
                .then(UtcDateTime::now)
                .transpose()?,
        ))
    }

    pub(super) fn modification<M: Model>() -> Result<Self> {
        Ok(Self(
            M::FIELDS
                .iter()
                .any(|f| f.timestamp == Some(AutoTimestamp::Modified))
                .then(UtcDateTime::now)
                .transpose()?,
        ))
    }

    // Incoming values have already been checked for forbidden assignments.
    pub(super) fn insert<M: Model>(self, row: &mut Vec<Assignment<M>>) {
        if let Some(now) = self.0 {
            for field in M::FIELDS.iter().filter(|f| f.timestamp.is_some()) {
                row.push(Assignment(field, Node::Literal(now.scalar()), PhantomData));
            }
        }
    }

    pub(super) fn update<M: Model>(
        self,
        sql: &mut Sql,
        dialect: Dialect,
        mut wrote: bool,
    ) -> Result<bool> {
        if let Some(now) = self.0 {
            for field in M::FIELDS
                .iter()
                .filter(|f| f.timestamp == Some(AutoTimestamp::Modified))
            {
                if wrote {
                    sql.push(", ");
                }
                sql.push(ident(field.column)).push(" = ");
                bind(sql, dialect, field, &now.scalar())?;
                wrote = true;
            }
        }
        Ok(wrote)
    }
}
