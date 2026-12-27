//! A local, count-only impact report. No HTTP or direct storage API is
//! granted. Even a completely empty report cannot authorize a deletion.
use super::{
    Migrations, Schema, Table, diagnostic_id,
    schema::{Column, ident},
};
use crate::{
    Error, Project, Result,
    data::{
        Kind, ObjectId, OnDelete,
        query::{GROUP_BINDS, bind_key},
    },
    db::{self, Conn, Dialect, Pool, TxMode},
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub(super) struct Preview {
    model: String,
    scope: &'static str,
    preview_only: bool,
    authorization_checked: bool,
    // Only cascades reach additional deletion targets. A row reached
    // through several relationships appears here just once.
    cascade_rows: usize,
    references: Vec<Impact>,
}

#[derive(Serialize)]
struct Impact {
    parent: String,
    child: String,
    column: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope_columns: Option<(String, String)>,
    on_delete: OnDelete,
    direct_rows: u64,
    via_cascade_rows: u64,
}

impl Project {
    pub(crate) async fn preview_delete(&self, model: &str, id: ObjectId) -> Result<impl Serialize> {
        let pool = self.catalog_pool().await?;
        let result = self.migrations().delete_impact(&pool, model, id).await;
        pool.close().await;
        result
    }
}

impl Migrations {
    pub(super) async fn delete_impact(
        &self,
        pool: &Pool,
        model: &str,
        id: ObjectId,
    ) -> Result<Preview> {
        let schema = self.schema()?;
        let (name, target) = schema
            .models
            .get_key_value(model)
            .ok_or(Error::Invalid("expected a managed model name"))?;
        if !matches!(
            (target.column("id")?.kind, id),
            (Kind::Key, ObjectId::Integer(_)) | (Kind::UuidKey, ObjectId::Uuid(_))
        ) {
            return Err(Error::Invalid("key type does not match model"));
        }
        // Verify the registered history and installed definitions before
        // interpolating identifiers. All row counts use a single snapshot.
        self.constraints(pool.dialect())?.verify(pool, self).await?;
        let mut tx = pool.begin_with(TxMode::Snapshot, None).await?;
        let result = inspect(&schema, name, target, id, &mut tx).await;
        tx.rollback().await?;
        result
    }
}

async fn inspect(
    schema: &Schema,
    name: &str,
    target: &Table,
    id: ObjectId,
    conn: &mut Conn,
) -> Result<Preview> {
    let mut exists = db::query("SELECT 1 FROM ");
    exists.push(ident(&target.name)).push(" WHERE id = ");
    bind_key(&mut exists, id, conn.dialect(), target.column("id")?.native);
    if exists.fetch_optional(&mut *conn).await?.is_none() {
        return Err(Error::NotFound);
    }
    let mut impacts = BTreeMap::new();
    let mut visited = BTreeSet::from([(name, id)]);
    let mut frontier = BTreeMap::from([(name, vec![id])]);
    let mut direct = true;
    while !frontier.is_empty() {
        let mut next = BTreeMap::<&str, Vec<ObjectId>>::new();
        for (parent_name, ids) in frontier {
            let parent = &schema.models[parent_name];
            for (child_name, child) in &schema.models {
                for field in &child.columns {
                    if field.target.as_deref() != Some(parent.name.as_str()) {
                        continue;
                    }
                    let action = field.on_delete.ok_or(Error::Internal)?;
                    let scope = schema.scope_pair(child, field)?;
                    let impact =
                        impacts
                            .entry((child_name, &field.name))
                            .or_insert_with(|| Impact {
                                parent: parent_name.to_owned(),
                                child: child_name.clone(),
                                column: field.name.clone(),
                                scope_columns: scope
                                    .map(|(local, remote)| (local.to_owned(), remote.to_owned())),
                                on_delete: action,
                                direct_rows: 0,
                                via_cascade_rows: 0,
                            });
                    let count = if direct {
                        &mut impact.direct_rows
                    } else {
                        &mut impact.via_cascade_rows
                    };
                    for keys in ids.chunks(GROUP_BINDS) {
                        let cascade = action == OnDelete::Cascade;
                        let query =
                            referencing(child, field, parent, scope, keys, cascade, conn.dialect());
                        if cascade {
                            let kind = child.column("id")?.kind;
                            *count += query
                                .stream(
                                    conn,
                                    |row| diagnostic_id(&row, 0, kind),
                                    |key| {
                                        if visited.insert((child_name.as_str(), key)) {
                                            next.entry(child_name).or_default().push(key);
                                        }
                                        std::future::ready(Ok(()))
                                    },
                                )
                                .await?;
                        } else {
                            let row = query.fetch_one(&mut *conn).await?;
                            *count += u64::try_from(row.try_get::<i64>(0)?)
                                .map_err(|_| Error::Storage)?;
                        }
                    }
                }
            }
        }
        frontier = next;
        direct = false;
    }
    Ok(Preview {
        model: name.to_owned(),
        scope: "managed_model_foreign_keys",
        preview_only: true,
        authorization_checked: false,
        cascade_rows: visited.len() - 1,
        references: impacts.into_values().collect(),
    })
}

fn referencing(
    child: &Table,
    field: &Column,
    parent: &Table,
    scope: Option<(&str, &str)>,
    ids: &[ObjectId],
    cascade: bool,
    dialect: Dialect,
) -> db::Statement {
    // Only cascades need key material in memory. Count restrictions and
    // nullable references on the server without selecting their rows.
    let mut sql = db::query(match (cascade, dialect) {
        (true, _) => "SELECT c.id FROM ",
        (false, Dialect::MySql) => "SELECT CAST(COUNT(*) AS SIGNED) FROM ",
        _ => "SELECT COUNT(*) FROM ",
    });
    let column = ident(&field.name);
    sql.push(ident(&child.name)).push(" AS c");
    if let Some((local, remote)) = scope {
        sql.push(" JOIN ").push(ident(&parent.name)).push(format!(
            " AS p ON c.{column}=p.id AND c.{}=p.{}",
            ident(local),
            ident(remote)
        ));
    }
    sql.push(format!(" WHERE c.{column} IN ("));
    for (index, key) in ids.iter().enumerate() {
        if index > 0 {
            sql.push(", ");
        }
        bind_key(&mut sql, *key, dialect, field.native);
    }
    sql.push(")");
    sql
}
