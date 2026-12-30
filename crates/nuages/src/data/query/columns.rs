//! Resource reads can select a request-specific subset of a model's columns.
//! Keep the typed key for grouping embedded rows, independently of whether
//! the response exposes it. Never construct a model with missing fields.
use super::{
    BTreeMap, Column, Conn, Dialect, Field, Joined, Json, ListWindow, Model, Page, QuerySet,
    Result, Row, Sql, Store, decode_join, decode_page, decode_relations, ident,
    relations::bind_limit,
};
use crate::data::ColumnReader;

pub(crate) struct ReadColumns<M: Model> {
    key: Column<M, M::Id>,
    show_key: bool,
    fields: Vec<(&'static Field, ColumnReader)>,
    joins: Vec<(&'static Field, &'static str)>,
}

pub(crate) struct SelectedRow<M: Model> {
    pub key: M::Id,
    pub fields: Vec<(&'static Field, Json)>,
    pub usernames: BTreeMap<&'static str, String>,
}

impl<M: Model> ReadColumns<M> {
    pub(crate) fn new(visible: impl Fn(&Field) -> bool) -> Option<Self> {
        if M::COLUMN_READERS.len() != M::FIELDS.len() {
            return None;
        }
        let key = M::field("id").ok()?;
        let fields: Vec<_> = M::FIELDS
            .iter()
            .zip(M::COLUMN_READERS.iter().copied())
            .filter(|(field, _)| !field.kind.is_key() && visible(field))
            .collect();
        if fields.len() + 1 == M::FIELDS.len() {
            return None;
        }
        let joins = fields
            .iter()
            .filter(|(field, _)| field.related.contains(&"username"))
            .map(|&(field, _)| (field, "username"))
            .collect();
        Some(Self {
            key: Column::__new(key),
            show_key: visible(key),
            fields,
            joins,
        })
    }

    fn columns(&self) -> impl Iterator<Item = &'static Field> {
        std::iter::once(self.key.field()).chain(self.fields.iter().map(|&(field, _)| field))
    }

    pub(super) fn cursor_selection(
        &self,
        query: &QuerySet<M>,
        dialect: super::Dialect,
    ) -> Result<super::Sql> {
        query.row_selection(dialect, self.columns(), &self.joins, None)
    }

    pub(super) fn decode(&self, row: &Row) -> Result<SelectedRow<M>> {
        self.decode_as(row, None)
    }

    fn decode_as(&self, row: &Row, aliases: Option<&[String]>) -> Result<SelectedRow<M>> {
        let id = M::Id::read(
            row,
            aliases.map_or(self.key.field().column, |names| &names[0]),
        )?;
        let mut fields = Vec::with_capacity(self.fields.len() + usize::from(self.show_key));
        if self.show_key {
            fields.push((self.key.field(), id.json()));
        }
        for (index, &(field, read)) in self.fields.iter().enumerate() {
            let column = aliases.map_or(field.column, |names| &names[index + 1]);
            fields.push((field, read(row, column)?));
        }
        Ok(SelectedRow {
            key: id,
            fields,
            usernames: decode_relations(row, self.fields.len() + 1, &self.joins)?,
        })
    }

    pub(crate) async fn get(
        &self,
        conn: &mut Conn,
        query: &QuerySet<M>,
        id: M::Id,
    ) -> Result<SelectedRow<M>> {
        let sql = query.select_rows(conn.dialect(), self.columns(), &self.joins, Some(id), None)?;
        self.decode(&Row(sql.fetch_one(conn).await?))
    }

    pub(crate) async fn first(
        &self,
        conn: &mut Conn,
        query: &QuerySet<M>,
    ) -> Result<Option<SelectedRow<M>>> {
        query
            .select_rows(
                conn.dialect(),
                self.columns(),
                &self.joins,
                None,
                Some((1, 0)),
            )?
            .fetch_optional(conn)
            .await?
            .map(|row| self.decode(&Row(row)))
            .transpose()
    }

    pub(crate) async fn page(
        &self,
        conn: &mut Conn,
        query: &QuerySet<M>,
        window: ListWindow,
    ) -> Result<Page<SelectedRow<M>>> {
        let sql = query.select_rows(
            conn.dialect(),
            self.columns(),
            &self.joins,
            None,
            Some(window.fetch),
        )?;
        decode_page(
            sql.fetch_all(conn).await?,
            window.number,
            window.size,
            |row| self.decode(row),
        )
    }
}

// The schema and visibility query are bound to the child model before
// erasing its type. SQL aliases never collide with physical model columns.
type Condition = dyn Fn(&mut Sql, Dialect) -> Result<()> + Send + Sync;
type LeafDecoder<'a> = dyn Fn(&Row) -> Result<Option<Json>> + Send + Sync + 'a;

pub(crate) struct JoinedLeaf<'a> {
    pub(crate) via: &'static Field,
    columns: Vec<(&'static Field, String)>,
    condition: Box<Condition>,
    decode: Box<LeafDecoder<'a>>,
}

impl<M: Model> ReadColumns<M> {
    pub(crate) fn join<'a>(
        self,
        via: &'static Field,
        target: QuerySet<M>,
        render: impl Fn(SelectedRow<M>) -> Json + Send + Sync + 'a,
    ) -> Option<JoinedLeaf<'a>> {
        if !self.joins.is_empty() || via.target != Some(M::TABLE) {
            return None;
        }
        let names: Vec<_> = self
            .columns()
            .enumerate()
            .map(|(i, _)| format!("$nested{i}"))
            .collect();
        let columns = self.columns().zip(names.iter().cloned()).collect();
        Some(JoinedLeaf {
            via,
            columns,
            condition: Box::new(move |sql, dialect| {
                sql.push(" LEFT JOIN ")
                    .push(ident(M::TABLE))
                    .push(" AS q1 ON q1.id = q0.")
                    .push(ident(via.column))
                    .push(" AND (");
                target.conditions(sql, dialect, 1)?;
                sql.push(")");
                Ok(())
            }),
            decode: Box::new(move |row| {
                // The physical child key is the presence bit even if hidden.
                if row.0.is_null(names[0].as_str())? {
                    return Ok(None);
                }
                let value = render(self.decode_as(row, Some(&names))?);
                Ok(value
                    .as_object()
                    .is_some_and(|o| !o.is_empty())
                    .then_some(value))
            }),
        })
    }
}

impl JoinedLeaf<'_> {
    pub(super) fn project(&self, sql: &mut Sql, dialect: Dialect) {
        for (field, name) in &self.columns {
            sql.push(", ")
                .push(field.expression(dialect, 1))
                .push(" AS ")
                .push(ident(name));
        }
    }

    pub(super) fn join(&self, sql: &mut Sql, dialect: Dialect) -> Result<()> {
        (self.condition)(sql, dialect)
    }

    // A related scope may need organization binding only when its SQL
    // is rendered. Let the ordinary reader validate the parent and request
    // the child only for actual, non-null keys. Never retry after dispatch.
    pub(crate) async fn read<M: Model>(
        &self,
        conn: &mut Conn,
        query: &QuerySet<M>,
        joins: &[(&Field, &str)],
        id: Option<M::Id>,
        window: ListWindow,
    ) -> Result<Option<Page<(Joined<M>, Option<Json>)>>> {
        let dialect = conn.dialect();
        let limit = if id.is_none() {
            Some(window.fetch)
        } else {
            None
        };
        let Ok(sql) =
            query.select_including(dialect, M::FIELDS.iter(), joins, id, limit, Some(self))
        else {
            return Ok(None);
        };
        if sql.bind_count() > bind_limit(dialect) {
            return Ok(None);
        }
        let rows = sql.fetch_all(conn).await?;
        decode_page(rows, window.number, window.size, |row| {
            Ok((decode_join(row, joins)?, (self.decode)(row)?))
        })
        .map(Some)
    }
}
