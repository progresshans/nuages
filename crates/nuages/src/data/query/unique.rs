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

    pub(in crate::data) fn lookup(&self, row: &[Assignment<M>]) -> Result<Query<M>> {
        // Validate individual values even on the existing-row path. Required
        // fields without defaults are checked on insert, as in insert_scoped.
        validate(row, false)?;
        let mut query = Query::new(Filter::all());
        for Assignment(field, node, _) in row {
            let value = node.literal()?;
            if self.is_key(field) {
                // A nullable unique key can identify a row only when present.
                if matches!(value, Scalar::Null) {
                    return Err(Error::Invalid(field.name));
                }
                query = query.filter(Filter::new(Expr::Eq(field, value.clone())));
            }
        }
        if self.update && row.len() == self.fields.len() {
            return Err(Error::Invalid("empty upsert update"));
        }
        Ok(query)
    }
}

impl<M> Clone for Assignment<M> {
    fn clone(&self) -> Self {
        Self(self.0, self.1.clone(), PhantomData)
    }
}
