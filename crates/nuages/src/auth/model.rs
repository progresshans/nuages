//! The model marker is process-local. Only the selected storage table belongs
//! in migration history. Both schema and runtime queries use the same binding.

use std::{any::TypeId, borrow::Cow, sync::Arc};

use super::{Accounts, Error, Result, SCHEMA};
#[cfg(any(test, feature = "postgres", feature = "mysql"))]
use crate::db::Dialect;
use crate::{
    User,
    data::{Entity, Kind, Ref, UuidRef},
};

#[derive(Clone, Copy)]
pub(super) struct UserModel {
    pub id: TypeId,
    reference: TypeId,
    optional_reference: TypeId,
    pub(super) key_kind: Kind,
    pub(super) table: &'static str,
    pub(super) columns: &'static [&'static str],
}

impl UserModel {
    pub fn of<M: Entity>() -> Self {
        let (reference, optional_reference) = if M::KEY_KIND == Kind::UuidKey {
            (
                TypeId::of::<UuidRef<M>>(),
                TypeId::of::<Option<UuidRef<M>>>(),
            )
        } else {
            (TypeId::of::<Ref<M>>(), TypeId::of::<Option<Ref<M>>>())
        };
        Self {
            id: TypeId::of::<M>(),
            reference,
            optional_reference,
            key_kind: M::KEY_KIND,
            table: M::TABLE,
            columns: M::COLUMNS,
        }
    }
}

impl Accounts {
    /// Choose the project's account marker before creating migrations.
    /// The public columns are a positive integer key and the username.
    /// Profile data belongs in a related model, outside the credential table.
    #[must_use]
    pub fn user_model<M: Entity>(mut self) -> Self {
        self.model = UserModel::of::<M>();
        self
    }

    /// The account table referenced by application models.
    pub fn user_table(&self) -> &'static str {
        self.public_model().table
    }

    pub(crate) fn account_type(&self) -> TypeId {
        self.public_model().id
    }

    fn public_model(&self) -> UserModel {
        self.identity
            .filter(|i| i.active)
            .map_or(self.model, |i| i.public)
    }

    pub(crate) fn reference_type(&self, nullable: bool) -> TypeId {
        if nullable {
            self.public_model().optional_reference
        } else {
            self.public_model().reference
        }
    }

    pub(crate) fn schema(&self) -> Result<String> {
        Ok(UserTable::new(self)?.sql(SCHEMA).into_owned())
    }
}

/// Identifiers entering runtime SQL must come from this checked descriptor.
/// Double quotes are also identifiers in the configured MySQL ANSI_QUOTES mode.
#[derive(Clone, Default)]
pub(super) struct UserTable(Option<Arc<str>>);

impl UserTable {
    pub fn new(config: &Accounts) -> Result<Self> {
        let model = config.model;
        if model.id == TypeId::of::<User>() {
            return Ok(Self(None));
        }
        if model.key_kind != crate::data::Kind::Key {
            return Err(Error::Schema(
                "the account entity requires an integer id".into(),
            ));
        }
        if model.columns.len() != 2
            || !model.columns.contains(&"id")
            || !model.columns.contains(&"username")
        {
            return Err(Error::Schema(
                "the account entity must expose only id and username".into(),
            ));
        }
        Self::custom(model.table)
    }

    pub(super) fn custom(name: &str) -> Result<Self> {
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

    pub fn name(&self) -> &str {
        self.0.as_deref().unwrap_or(User::TABLE)
    }

    pub fn sql(&self, source: &'static str) -> Cow<'static, str> {
        match &self.0 {
            Some(name) => Cow::Owned(source.replace(User::TABLE, name)),
            None => Cow::Borrowed(source),
        }
    }
}

/// Keep the P0 history portable. An on-disk SQL body is never a server query:
/// extract the identity, validate the whole known source and render a trusted
/// per-engine template. Unknown module versions need an explicit migration.
#[cfg(any(test, feature = "postgres", feature = "mysql"))]
pub(crate) fn module_ddl(dialect: Dialect, sqlite_source: &str) -> Result<Vec<String>> {
    let unknown = || Error::Schema("unknown account migration definition".into());
    let source = sqlite_source.trim();
    let token = source
        .strip_prefix("CREATE TABLE ")
        .and_then(|s| s.split_once(" ("))
        .map(|(name, _)| name)
        .ok_or_else(unknown)?;
    let users = if token == User::TABLE {
        UserTable(None)
    } else {
        let name = token
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .ok_or_else(unknown)?;
        if (dialect == Dialect::Postgres && name.len() > 63)
            || (dialect == Dialect::MySql && name.len() > 64)
        {
            return Err(Error::Schema(
                "account identifier exceeds the database limit".into(),
            ));
        }
        UserTable::custom(name)?
    };
    if users.sql(SCHEMA).trim() != source {
        return Err(unknown());
    }
    let ddl = match dialect {
        Dialect::Sqlite => SCHEMA,
        Dialect::Postgres => include_str!("schema_postgres.sql"),
        Dialect::MySql => include_str!("schema_mysql.sql"),
    };
    Ok(users
        .sql(ddl)
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_history_rejects_unknown_sql_or_untrusted_identifiers() {
        for dialect in [Dialect::Postgres, Dialect::MySql] {
            let source = SCHEMA.replace(User::TABLE, "\"member_accounts\"");
            assert!(module_ddl(dialect, &source).is_ok());
            for unsupported in [
                format!("{source} SELECT 1"),
                SCHEMA.replace(User::TABLE, "\"invalid.name\""),
                SCHEMA.replace(User::TABLE, "\"nuages_session\""),
                SCHEMA.replace(User::TABLE, &format!("\"{}\"", "x".repeat(65))),
            ] {
                assert!(matches!(
                    module_ddl(dialect, &unsupported),
                    Err(Error::Schema(_))
                ));
            }
        }
    }
}
