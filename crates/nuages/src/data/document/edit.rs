//! Typed document paths are shared with SQL predicates. Mutations keep the
//! original JSON number representation and never round-trip through a DB cast.
use super::{JsonDocument, JsonSegment, MAX_DEPTH, TOO_DEEP, validate};
use crate::{
    Error, Result,
    data::{Column, Model, QuerySet, RecordKey, Revision, Store, Transaction, query},
};
use serde_json::Value;

/// A sequence of literal object keys and zero-based array indexes.
/// `key("0")` and `index(0)` are distinct. An empty path selects the root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct JsonPath(Vec<JsonSegment>);

impl JsonPath {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    pub fn key(mut self, name: impl Into<String>) -> Self {
        self.0.push(JsonSegment::Key(name.into()));
        self
    }

    pub fn index(mut self, index: u32) -> Self {
        self.0.push(JsonSegment::Index(index));
        self
    }

    pub(crate) fn segments(&self) -> &[JsonSegment] {
        &self.0
    }
}

/// A single edit. Setting JSON `null` keeps the member or array entry.
#[derive(Clone, Debug, PartialEq)]
pub enum JsonPatch {
    /// Add or replace an object member, replace an existing array entry,
    /// or replace the document at the root. Parents must already exist.
    Set(JsonDocument),
    /// Remove an existing member or array entry. Following entries shift left.
    /// Removing the root is invalid.
    Remove,
}

const INVALID_PATH: Error = Error::Invalid("JSON path");

impl JsonDocument {
    /// A JSON null is `Some(Value::Null)`. A missing key, out-of-range index
    /// or container of the wrong type gives `None`.
    pub fn get_path(&self, path: &JsonPath) -> Option<&Value> {
        let mut current = self.as_value();
        for segment in path.segments() {
            current = match segment {
                JsonSegment::Key(key) => current.get(key)?,
                JsonSegment::Index(index) => current.get(*index as usize)?,
            };
        }
        Some(current)
    }

    /// Apply one edit, leaving this document unchanged on error.
    pub fn patch(&mut self, path: &JsonPath, patch: JsonPatch) -> Result<()> {
        let Some((leaf, parents)) = path.segments().split_last() else {
            let JsonPatch::Set(replacement) = patch else {
                return Err(INVALID_PATH);
            };
            *self = replacement;
            return Ok(());
        };
        let mut parent = &mut self.0;
        for segment in parents {
            parent = match segment {
                JsonSegment::Key(key) => parent.get_mut(key),
                JsonSegment::Index(index) => parent.get_mut(*index as usize),
            }
            .ok_or(INVALID_PATH)?;
        }
        if let JsonPatch::Set(replacement) = &patch {
            let remaining = MAX_DEPTH
                .checked_sub(path.segments().len())
                .ok_or(TOO_DEEP)?;
            validate(replacement.as_value(), remaining)?;
        }
        match (parent, leaf) {
            (Value::Object(map), JsonSegment::Key(key)) => match patch {
                JsonPatch::Set(value) => {
                    map.insert(key.clone(), value.into_value());
                }
                JsonPatch::Remove => {
                    map.remove(key).ok_or(INVALID_PATH)?;
                }
            },
            (Value::Array(array), JsonSegment::Index(index)) => {
                let index = *index as usize;
                if index >= array.len() {
                    return Err(INVALID_PATH);
                }
                match patch {
                    JsonPatch::Set(value) => array[index] = value.into_value(),
                    JsonPatch::Remove => {
                        array.remove(index);
                    }
                }
            }
            _ => return Err(INVALID_PATH),
        }
        Ok(())
    }
}

mod sealed {
    pub trait Field {}
    impl Field for super::JsonDocument {}
    impl Field for Option<super::JsonDocument> {}
}

/// A required or nullable [JsonDocument] column.
pub trait JsonField: Store + From<JsonDocument> + sealed::Field + 'static {}
impl JsonField for JsonDocument {}
impl JsonField for Option<JsonDocument> {}

impl Transaction {
    /// Edit a document in a locked, scoped storage row. The same query,
    /// revision and transaction also guard the write. Model-level access
    /// checks still apply. Private and write-only columns are rejected.
    ///
    /// SQL NULL has no document to edit. Initialize that column with a
    /// regular update first. See [JsonPatch] for edit semantics.
    pub async fn patch_json<M: Model, T: JsonField>(
        &mut self,
        query: &QuerySet<M>,
        id: impl RecordKey<M>,
        expected: Option<Revision>,
        column: Column<M, T>,
        path: &JsonPath,
        patch: JsonPatch,
    ) -> Result<M> {
        let field = query::registered::<M>(column.field())?;
        if field.kind != T::KIND || field.nullable != T::NULLABLE {
            return Err(Error::Invalid("JSON column"));
        }
        // Storage-only models have no HTTP update permissions. Use the
        // same readable column set as typed projections on this connection.
        if !M::COLUMNS.contains(&field.column) {
            return Err(Error::Forbidden);
        }
        let row = self.lock(query, id).await?;
        match (row.revision(), expected) {
            (Some(current), Some(revision)) if current != revision => {
                return Err(Error::StaleVersion);
            }
            (None, Some(_)) | (Some(_), None) => return Err(Error::Invalid("version")),
            _ => {}
        }
        let value = row.value(field);
        drop(row);
        if field.nullable && value.is_null() {
            return Err(Error::Invalid("SQL NULL document"));
        }
        let mut doc = JsonDocument::unwrap_wire(value, field.nullable)?;
        doc.patch(path, patch)?;
        self.update(query, id, expected, vec![column.set(doc.into())])
            .await
    }
}
