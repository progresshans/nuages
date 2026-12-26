//! A write identity must describe exactly one declared unique constraint.
//! The organization is part of the database key, never caller input.
use super::*;

pub(in crate::data) struct Unique<M> {
    fields: Vec<&'static Field>,
    pub(in crate::data) update: bool,
    marker: Marker<M>,
}

impl<M: Model> Unique<M> {
    pub(in crate::data) fn new(fields: Vec<&'static Field>, update: bool) -> Result<Self> {
        if update && M::FIELDS.iter().any(|f| f.kind == Kind::Revision) {
            return Err(Error::Invalid(
                "updating a versioned row requires an expected revision",
            ));
        }
        let mut names = BTreeSet::new();
        for field in &fields {
            registered::<M>(field)?;
            if M::SCOPE == Some(field.name) {
                return Err(Error::Forbidden);
            }
            if field.kind.is_key() || field.kind == Kind::Revision || !names.insert(field.name) {
                return Err(Error::Invalid(field.name));
            }
        }
        if let Some(scope) = M::SCOPE {
            names.insert(scope);
        }
        let column = fields.len() == 1 && fields[0].unique && M::SCOPE.is_none();
        let group = M::UNIQUE.iter().any(|group| {
            group.len() == names.len() && group.iter().all(|name| names.contains(name))
        });
        if fields.is_empty() || !(column || group) {
            return Err(Error::Invalid(
                "expected a declared unique key including the active scope",
            ));
        }
        Ok(Self {
            fields,
            update,
            marker: PhantomData,
        })
    }

    pub(in crate::data) fn is_key(&self, field: &Field) -> bool {
        self.fields.iter().any(|f| f.name == field.name)
    }

    /// A single SQL statement may not affect the same row twice on every
    /// engine. Catch repeats even across separate groups or bind chunks.
    pub(in crate::data) fn validate_batch(&self, rows: &[Vec<Assignment<M>>]) -> Result<()> {
        let mut seen = HashSet::with_capacity(rows.len());
        for row in rows {
            let values = self.values(row)?;
            if !seen.insert(values) {
                return Err(Error::Invalid("duplicate conflict key"));
            }
        }
        Ok(())
    }

    fn values<'a>(&self, row: &'a [Assignment<M>]) -> Result<Vec<&'a Scalar>> {
        validate(row, false)?;
        for Assignment(_, node, _) in row {
            node.literal()?;
        }
        let mut values = Vec::with_capacity(self.fields.len());
        for field in &self.fields {
            let value = row
                .iter()
                .find(|v| v.field().name == field.name)
                .ok_or(Error::Invalid(field.name))?
                .1
                .literal()?;
            // A nullable unique key can identify a row only when present.
            if matches!(value, Scalar::Null) {
                return Err(Error::Invalid(field.name));
            }
            values.push(value);
        }
        if self.update && row.len() == self.fields.len() {
            return Err(Error::Invalid("empty upsert update"));
        }
        Ok(values)
    }

    pub(in crate::data) fn lookup(&self, row: &[Assignment<M>]) -> Result<Query<M>> {
        // Validate individual values even on the existing-row path. Required
        // fields without defaults are checked on insert, as in insert_scoped.
        let mut query = Query::new(Filter::all());
        for (&field, value) in self.fields.iter().zip(self.values(row)?) {
            query = query.filter(Filter::new(Expr::Eq(field, value.clone())));
        }
        Ok(query)
    }

    // PostgreSQL and SQLite can name the exact conflict target. Keep
    // server-generated keys, organization and omitted defaults untouched.
    pub(super) fn write(&self, sql: &mut Sql, columns: &[&'static Field]) -> Result<()> {
        let mut keys = self
            .fields
            .iter()
            .map(|f| ident(f.column))
            .collect::<Vec<_>>();
        if let Some(scope) = M::SCOPE {
            keys.push(ident(M::field(scope)?.column));
        }
        sql.push(" ON CONFLICT (")
            .push(keys.join(","))
            .push(") DO ");
        if self.update {
            let assignments = columns
                .iter()
                .filter(|f| !f.kind.is_key() && M::SCOPE != Some(f.name) && !self.is_key(f))
                .map(|f| {
                    let column = ident(f.column);
                    format!("{column} = excluded.{column}")
                })
                .collect::<Vec<_>>();
            sql.push("UPDATE SET ").push(assignments.join(","));
        } else {
            sql.push("NOTHING");
        }
        Ok(())
    }
}

impl<M> Clone for Assignment<M> {
    fn clone(&self) -> Self {
        Self(self.0, self.1.clone(), PhantomData)
    }
}
