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
            if field.kind.is_key()
                || field.kind == Kind::Revision
                || field.timestamp.is_some()
                || field.generated.is_some()
                || !names.insert(field.name)
            {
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

    pub(in crate::data) fn lookup(&self, row: &[Assignment<M>]) -> Result<QuerySet<M>> {
        // Validate individual values even on the existing-row path. Required
        // fields without defaults are checked on insert, as in insert_scoped.
        let mut query = QuerySet::new(Filter::all());
        for (&field, value) in self.fields.iter().zip(self.values(row)?) {
            query = query.filter_expr(Filter::new(Expr::Eq(field, value.clone())));
        }
        Ok(query)
    }

    // Called for one validated insert group after restoring its savepoint.
    // MySQL cannot name an upsert key. Pin existing rows by the declared
    // key and the active organization before writing by primary key.
    pub(in crate::data) async fn mysql_matches(
        &self,
        conn: &mut Conn,
        scope: Option<Scope>,
        rows: &[Vec<Assignment<M>>],
    ) -> Result<Option<Vec<Option<M::Id>>>> {
        let &[field] = self.fields.as_slice() else {
            return Ok(None);
        };
        // Other unique keys or self references can make input order
        // observable across inserts and updates. Custom field validation
        // keeps the ordinary per-row path, including write readback.
        let unique_columns = M::FIELDS
            .iter()
            .filter(|f| f.unique && !f.kind.is_key())
            .count();
        if rows.len() < 2
            || !matches!(field.kind, Kind::Integer | Kind::Text)
            || M::COLUMN_READERS.len() != M::FIELDS.len()
            || unique_columns + M::UNIQUE.len() != 1
            || !M::conditional_unique().is_empty()
            || M::FIELDS
                .iter()
                .any(|f| f.target == Some(M::TABLE) || M::text_rule(f.name).is_some())
        {
            return Ok(None);
        }
        let mut positions = std::collections::HashMap::with_capacity(rows.len());
        let mut keys = Vec::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            let key = row
                .iter()
                .find(|a| self.is_key(a.field()))
                .ok_or(Error::Invalid(field.name))?
                .1
                .literal()?;
            positions.insert(key, i);
            keys.push(key.clone());
        }
        let primary = M::field("id")?;
        let dialect = conn.dialect();
        let query = QuerySet::<M>::new(Filter::new(Expr::In(field, keys))).in_scope(scope)?;
        let mut sql = query.row_selection(dialect, M::FIELDS.iter(), &[], None)?;
        sql.push(" ORDER BY q0.id").push(dialect.for_update());
        let matches = sql
            .collect_rows(conn, |raw| {
                let row = Row(raw);
                // Retain the existing-row decode checks even for Ignore. Read
                // the actual stored key, independent of any display formatting.
                let id = M::Id::read(&row, primary.column)?;
                if id != M::decode(&row)?.id() {
                    return Err(Error::Storage);
                }
                let value = match field.kind {
                    Kind::Text => String::read(&row, field.column)?.scalar(),
                    Kind::Integer => i64::read(&row, field.column)?.scalar(),
                    _ => return Err(Error::Invalid(field.name)),
                };
                Ok((id, value))
            })
            .await?;
        if matches.is_empty() {
            return Ok(None);
        }
        let mut matched = vec![None; rows.len()];
        for (id, value) in matches {
            // A collation can equate different input bytes. Never guess a
            // position. The existing single-key lookup handles such cases.
            let Some(index) = positions.remove(&value) else {
                return Ok(None);
            };
            matched[index] = Some(id);
        }
        Ok(Some(matched))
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
                .filter(|f| {
                    !f.kind.is_key()
                        && M::SCOPE != Some(f.name)
                        && !self.is_key(f)
                        && f.timestamp != Some(crate::data::AutoTimestamp::Created)
                })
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
