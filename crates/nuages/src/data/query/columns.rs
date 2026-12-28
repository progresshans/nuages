//! Resource reads can select a request-specific subset of a model's columns.
//! Keep the typed key for grouping embedded rows, independently of whether
//! the response exposes it. Never construct a model with missing fields.
use super::{
    BTreeMap, Column, Conn, Field, Json, Model, Page, Query, Result, Row, Store, decode_page,
    decode_relations, paging,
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
        query: &Query<M>,
        dialect: super::Dialect,
    ) -> Result<super::Sql> {
        query.row_selection(dialect, self.columns(), &self.joins, None)
    }

    pub(super) fn decode(&self, row: &Row) -> Result<SelectedRow<M>> {
        let id = M::Id::read(row, self.key.field().column)?;
        let mut fields = Vec::with_capacity(self.fields.len() + usize::from(self.show_key));
        if self.show_key {
            fields.push((self.key.field(), id.json()));
        }
        for &(field, read) in &self.fields {
            fields.push((field, read(row, field.column)?));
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
        query: &Query<M>,
        id: M::Id,
    ) -> Result<SelectedRow<M>> {
        let sql = query.select_rows(conn.dialect(), self.columns(), &self.joins, Some(id), None)?;
        self.decode(&Row(sql.fetch_one(conn).await?))
    }

    pub(crate) async fn first(
        &self,
        conn: &mut Conn,
        query: &Query<M>,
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
        query: &Query<M>,
        number: u32,
        size: u32,
    ) -> Result<Page<SelectedRow<M>>> {
        let sql = query.select_rows(
            conn.dialect(),
            self.columns(),
            &self.joins,
            None,
            Some(paging(number, size)?),
        )?;
        decode_page(sql.fetch_all(conn).await?, number, size, |row| {
            self.decode(row)
        })
    }
}
