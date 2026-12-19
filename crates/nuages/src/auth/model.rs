//! The model marker is process-local. Only the selected storage table belongs
//! in migration history. Both schema and runtime queries use the same binding.

use std::{any::TypeId, borrow::Cow, sync::Arc};

use sqlx::AssertSqlSafe;

use super::{Accounts, Error, Result, SCHEMA};
use crate::{User, data::Entity};

#[derive(Clone, Copy)]
pub(super) struct UserModel {
    pub id: TypeId,
    table: &'static str,
    columns: &'static [&'static str],
}

impl UserModel {
    pub fn of<M: Entity>() -> Self {
        Self {
            id: TypeId::of::<M>(),
            table: M::TABLE,
            columns: M::COLUMNS,
        }
    }
}

impl Accounts {
    /// Choose the project's account marker before creating migrations. P0
    /// supports a positive integer key and the public username. Application
    /// profile data belongs in a related model, outside the credential table.
    #[must_use]
    pub fn user_model<M: Entity>(mut self) -> Self {
        self.model = UserModel::of::<M>();
        self
    }

    pub fn user_table(&self) -> &'static str {
        self.model.table
    }

    pub(crate) fn schema(&self) -> Result<String> {
        Ok(UserTable::new(self)?.render(SCHEMA).into_owned())
    }
}

/// Only a validated, quoted table identifier may replace the default
/// identifier in the framework's own static SQL. No value enters this path.
#[derive(Clone)]
pub(super) struct UserTable(Option<Arc<str>>);

impl UserTable {
    pub fn new(config: &Accounts) -> Result<Self> {
        let model = config.model;
        if model.id == TypeId::of::<User>() {
            return Ok(Self(None));
        }
        if model.columns.len() != 2
            || !model.columns.contains(&"id")
            || !model.columns.contains(&"username")
        {
            return Err(Error::Schema(
                "the account entity must expose only id and username".into(),
            ));
        }
        let name = model.table;
        let lower = name.to_ascii_lowercase();
        let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        if !valid
            || lower.starts_with("nuages_")
            || lower.starts_with("sqlite_")
            || lower.starts_with("pragma_")
            || matches!(
                lower.as_str(),
                "if" | "json_each" | "json_tree" | "jsonb_each" | "jsonb_tree"
            )
        {
            return Err(Error::Schema(
                "invalid or reserved account table identifier".into(),
            ));
        }
        Ok(Self(Some(format!("\"{name}\"").into())))
    }

    fn render(&self, source: &'static str) -> Cow<'static, str> {
        match &self.0 {
            Some(name) => Cow::Owned(source.replace(User::TABLE, name)),
            None => Cow::Borrowed(source),
        }
    }

    pub fn sql(&self, source: &'static str) -> AssertSqlSafe<Cow<'static, str>> {
        AssertSqlSafe(self.render(source))
    }
}
