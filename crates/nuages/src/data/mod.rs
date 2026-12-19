//! Typed storage for application services. Request permissions and audit records
//! belong to the service that owns the transaction, never to a SQL column.
mod migration;
mod query;
mod transaction;
mod types;

use crate::error::Error;
#[doc(hidden)]
pub use crate::error::Result;
pub use migration::Migrations;
pub use nuages_derive::{Model, schema};
pub use query::{Assignment, Column, Filter, Order, Page, Query};
pub use transaction::Transaction;
pub use types::{Change, Key, Ref, Revision};

#[doc(hidden)]
pub use serde_json::Value as Json;
#[doc(hidden)]
pub use types::{Row, Store};

use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

/// A foreign key may point to a framework table with only a few selectable
/// columns. Listing a column here does not expose it through a resource.
pub trait Entity: Send + Sync + 'static {
    const TABLE: &'static str;
    const COLUMNS: &'static [&'static str];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Key,
    Ref,
    Text,
    Bool,
    Revision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnDelete {
    Restrict,
    Cascade,
    SetNull,
}

/// Storage and request metadata produced from one field declaration.
/// The public read/write flags are upper bounds that policy may narrow.
#[derive(Debug, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub column: &'static str,
    pub kind: Kind,
    pub nullable: bool,
    pub unique: bool,
    pub default: Option<bool>,
    pub max_len: Option<usize>,
    pub target: Option<&'static str>,
    pub target_columns: &'static [&'static str],
    pub on_delete: Option<OnDelete>,
    pub from_actor: bool,
    pub label: &'static str,
    pub multiline: bool,
    pub readable: bool,
    pub create: bool,
    pub update: bool,
    pub related: &'static [&'static str],
}

impl Field {
    /// Whether omitting this writable field would leave no value to store.
    pub fn required_on_create(&self) -> bool {
        !self.nullable && self.default.is_none()
    }

    pub fn validate_text(&self, text: &str) -> Result<()> {
        if text.contains('\0') || self.max_len.is_some_and(|len| text.chars().count() > len) {
            return Err(Error::Invalid(self.name));
        }
        Ok(())
    }
}

/// A named, read-only subset of the model's explicitly readable fields.
/// Resource and row policies can narrow this list further. Relations retain
/// the model's declared subfields.
///
/// ```compile_fail
/// use nuages::data::{Key,Model,schema};
/// #[derive(Model)]
/// #[model(name = "catalog.Tag",table = "catalog_tag")]
/// #[schema(fields(id))]
/// struct Tag { id: Key<Tag>, internal: String }
/// schema!(TagView for Tag, fields(id, internal), read_only);
/// ```
///
/// ```compile_fail
/// use nuages::data::{Key,Model,schema};
/// #[derive(Model)]
/// #[model(name = "catalog.Tag",table = "catalog_tag")]
/// #[schema(fields(id))]
/// struct Tag { id: Key<Tag> }
/// schema!(TagView for Tag, fields(id, missing), read_only);
/// ```
pub trait ReadSchema<M: Model> {
    const FIELDS: &'static [&'static str];
}

/// Derive on a struct with an `id: Key<Self>`. An omitted `#[schema]` opts
/// into storage only. The default HTTP field set is empty in this case.
pub trait Model: Entity + Sized {
    const NAME: &'static str;
    /// Rust identifier for generated declarations, independent of the storage label.
    const RUST_NAME: &'static str = Self::NAME;
    const FIELDS: &'static [Field];
    const AUDIT_REQUIRED: bool;

    fn id(&self) -> Key<Self>;
    fn revision(&self) -> Option<Revision>;
    fn value(&self, field: &Field) -> Json;

    #[doc(hidden)]
    fn decode(row: &Row) -> Result<Self>;

    fn field(name: &str) -> Result<&'static Field> {
        Self::FIELDS
            .iter()
            .find(|f| f.name == name)
            .ok_or(Error::Invalid("field"))
    }

    fn assignment(field: &Field, value: Json) -> Result<Assignment<Self>> {
        Assignment::from_json(field, value)
    }

    fn insert(
        conn: &mut SqliteConnection,
        values: Vec<Assignment<Self>>,
    ) -> impl Future<Output = Result<Self>> + Send {
        query::insert(conn, values)
    }
}
