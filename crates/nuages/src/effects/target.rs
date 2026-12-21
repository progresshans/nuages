//! Existing effect tables store positive integer object IDs. UUIDs use a
//! disjoint negative token, never a truncated or hashed UUID. The mapping is
//! permanent because audit history and queued work can outlive a model row.
use std::collections::{BTreeSet, HashMap};

use crate::{
    Error, Result,
    data::{ObjectId, UuidKey},
    db::{self, Conn, Dialect, Pool},
};

pub(crate) const UUID_SCHEMA: &str = r#"
CREATE TABLE nuages_uuid_target (
    id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id > 0),
    object_uuid TEXT COLLATE BINARY NOT NULL UNIQUE CHECK (
        instr(object_uuid, char(0)) = 0 AND object_uuid GLOB (
            '[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]' || '-' ||
            '[0-9a-f][0-9a-f][0-9a-f][0-9a-f]' || '-' ||
            '[0-9a-f][0-9a-f][0-9a-f][0-9a-f]' || '-' ||
            '[0-9a-f][0-9a-f][0-9a-f][0-9a-f]' || '-' ||
            '[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]'
        )
    )
) STRICT;
"#;

fn token(id: i64) -> Result<i64> {
    if id <= 0 {
        return Err(Error::Storage);
    }
    Ok(-id)
}

/// Reads and removals never register an object. The integer path also works
/// on a database with no UUID module installed.
pub(crate) async fn lookup(conn: &mut Conn, object: ObjectId) -> Result<Option<i64>> {
    let key = match object {
        ObjectId::Integer(key) => return Ok(Some(key.get())),
        ObjectId::Uuid(key) => key,
    };
    db::query_scalar("SELECT id FROM nuages_uuid_target WHERE object_uuid = ?")
        .bind(key.to_string())
        .fetch_optional(conn)
        .await?
        .map(token)
        .transpose()
}

/// Run on the caller's write connection. The unique UUID and a fresh lookup
/// after a contested insert ensure both writers use the same durable token.
pub(crate) async fn register(conn: &mut Conn, object: ObjectId) -> Result<i64> {
    if let Some(id) = lookup(conn, object).await? {
        return Ok(id);
    }
    let sql = match conn.dialect() {
        Dialect::MySql => {
            "INSERT INTO nuages_uuid_target(object_uuid) VALUES (?)
            ON DUPLICATE KEY UPDATE object_uuid = object_uuid"
        }
        Dialect::Sqlite | Dialect::Postgres => {
            "INSERT INTO nuages_uuid_target(object_uuid) VALUES (?)
            ON CONFLICT(object_uuid) DO NOTHING"
        }
    };
    db::query(sql)
        .bind(object.to_string())
        .execute(&mut *conn)
        .await?;
    lookup(conn, object).await?.ok_or(Error::Storage)
}

/// Resolve only distinct UUID targets. Missing or invalid mappings must never
/// expose an internal negative number or turn a UUID into an integer key.
pub(super) async fn restore(
    pool: &Pool,
    objects: impl Iterator<Item = i64>,
) -> Result<HashMap<i64, UuidKey<()>>> {
    let mut ids = BTreeSet::new();
    for object in objects {
        if object < 0 {
            ids.insert(object.checked_neg().ok_or(Error::Storage)?);
        } else if object == 0 {
            return Err(Error::Storage);
        }
    }
    let ids: Vec<_> = ids.into_iter().collect();
    let mut found = HashMap::with_capacity(ids.len());
    for chunk in ids.chunks(512) {
        let mut stmt = db::query("SELECT id, object_uuid FROM nuages_uuid_target WHERE id IN (");
        for (i, id) in chunk.iter().enumerate() {
            if i != 0 {
                stmt.push(",");
            }
            stmt.push_bind(*id);
        }
        stmt.push(")");
        for (id, raw) in stmt.scalar::<(i64, String)>().fetch_all(pool).await? {
            let uuid = raw.parse().map_err(|_| Error::Storage)?;
            found.insert(token(id)?, uuid);
        }
    }
    Ok(found)
}

#[cfg(all(test, feature = "sqlite"))]
#[tokio::test]
async fn restores_distinct_targets_across_batch_boundaries() -> Result<()> {
    let sqlite = sqlx::SqlitePool::connect("sqlite::memory:").await?;
    sqlx::raw_sql(UUID_SCHEMA).execute(&sqlite).await?;
    sqlx::query(
        "WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ids WHERE n<513)
         INSERT INTO nuages_uuid_target(id,object_uuid)
         SELECT n, printf('00000000-0000-4000-8000-%012d',n) FROM ids",
    )
    .execute(&sqlite)
    .await?;
    let pool: Pool = sqlite.into();
    let ids = (-513..=-1).chain([-1, 1, i64::MAX]);
    let targets = restore(&pool, ids).await?;
    assert_eq!(targets.len(), 513);
    assert_eq!(
        targets[&-513].to_string(),
        "00000000-0000-4000-8000-000000000513"
    );
    for invalid in [0, i64::MIN] {
        assert!(matches!(
            restore(&pool, std::iter::once(invalid)).await,
            Err(Error::Storage)
        ));
    }
    Ok(())
}
