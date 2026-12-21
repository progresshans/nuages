use super::{Accounts, Error, Kind, Result, UserTable};
use crate::db::Dialect;

impl Accounts {
    pub(crate) fn identity_schema(&self) -> Result<Option<String>> {
        let Some(identity) = self.identity else {
            return Ok(None);
        };
        let model = identity.public;
        if model.key_kind != Kind::UuidKey
            || model.columns.len() != 2
            || !model.columns.contains(&"id")
            || !model.columns.contains(&"username")
            || model.table.eq_ignore_ascii_case(self.principal_table())
        {
            return Err(Error::Schema("a UUID identity requires its own table, a UUID primary key and only id and username as public columns".into()));
        }
        let public = UserTable::custom(model.table)?;
        let principal = UserTable::new(self)?;
        Ok(Some(ddl(Dialect::Sqlite, public.name(), principal.name())))
    }
}

fn ddl(dialect: Dialect, public: &str, principal: &str) -> String {
    let format = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";
    let (key, name, int, suffix, valid) = match dialect {
        Dialect::Sqlite => {
            let glob = [8, 4, 4, 4, 12].map(|n| "[0-9a-f]".repeat(n)).join("-");
            (
                "TEXT COLLATE BINARY",
                "TEXT COLLATE BINARY",
                "INTEGER",
                " STRICT",
                format!("instr(id, char(0))=0 AND id GLOB '{glob}'"),
            )
        }
        Dialect::Postgres => (
            "TEXT COLLATE \"C\"",
            "TEXT COLLATE \"C\"",
            "BIGINT",
            "",
            format!("char_length(id)=36 AND id ~ '{format}'"),
        ),
        Dialect::MySql => (
            "VARCHAR(36) COLLATE utf8mb4_0900_bin",
            "LONGTEXT COLLATE utf8mb4_0900_bin",
            "BIGINT",
            " ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin",
            format!("CHAR_LENGTH(id)=36 AND REGEXP_LIKE(id,'{format}','c')"),
        ),
    };
    format!("CREATE TABLE {public} (
    id {key} NOT NULL PRIMARY KEY CHECK ({valid}),
    principal_id {int} NOT NULL UNIQUE,
    username {name} NOT NULL,
    CONSTRAINT nuages_identity_principal FOREIGN KEY (principal_id) REFERENCES {principal} (id) ON DELETE RESTRICT
){suffix};
CREATE TABLE nuages_identity_state (
    singleton {int} NOT NULL PRIMARY KEY CHECK (singleton=1),
    stage_no {int} NOT NULL CHECK (stage_no IN (0,1,2))
){suffix};")
}

#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(crate) fn identity_ddl(dialect: Dialect, source: &str) -> Result<Vec<String>> {
    let invalid = || Error::Schema("unknown UUID account module".into());
    let parse = |raw: &str| {
        let name = raw
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .ok_or_else(invalid)?;
        if (dialect == Dialect::Postgres && name.len() > 63) || name.len() > 64 {
            return Err(invalid());
        }
        UserTable::custom(name)
    };
    let name = source
        .strip_prefix("CREATE TABLE ")
        .and_then(|s| s.split_once(" ("))
        .ok_or_else(invalid)?
        .0;
    let public = parse(name)?;
    let principal = source
        .split_once(" REFERENCES ")
        .and_then(|(_, s)| s.split_once(" ("))
        .ok_or_else(invalid)?
        .0;
    let principal = if principal == "nuages_user" {
        UserTable::default()
    } else {
        parse(principal)?
    };
    if source.trim() != ddl(Dialect::Sqlite, public.name(), principal.name()) {
        return Err(invalid());
    }
    Ok(ddl(dialect, public.name(), principal.name())
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}
