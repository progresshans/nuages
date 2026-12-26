//! InnoDB commits a table rename and the subsequent object changes separately.
//! The in-flight checksum covers the complete catalog on both sides, using
//! the old identifiers for comparison. Never guess completion by name alone.
use super::{Catalog, Error, Result, Step, Target, next_key, stable_minimum};
use serde_json::Value;
use sqlx::MySqlConnection;

pub(super) async fn before(
    conn: &mut MySqlConnection,
    step: &Step,
    current: &Catalog,
) -> Result<String> {
    if !step.object_checkpoint() {
        return current.hash();
    }
    let (proof, moved) = checkpoint(conn, step, current).await?;
    if moved {
        return Err(Error::Schema(
            "unexpected table rename or removal before DDL".into(),
        ));
    }
    Ok(proof)
}

pub(in crate::data::migration::server) async fn checkpoint(
    conn: &mut MySqlConnection,
    step: &Step,
    catalog: &Catalog,
) -> Result<(String, bool)> {
    let Target::Move(plan) = &step.target else {
        return super::removal::checkpoint(conn, step, catalog).await;
    };
    let from = &plan.from;
    let to = &step.table;
    let present = |name: &str| {
        catalog
            .0
            .iter()
            .any(|f| f.kind == "table" && f.table == name)
    };
    let moved = present(to);
    let invalid = || {
        Error::Schema(format!(
            "unexpected catalog for table rename {from} to {to}"
        ))
    };
    if present(from) == moved || (plan.rekey && !moved) {
        return Err(invalid());
    }
    let renamed = plan.rekey
        && catalog.0.iter().any(|fact| {
            fact.table == *to
                && match fact.kind {
                    "index" => plan.indexes.contains_key(&fact.name),
                    "constraint" => plan.checks.contains_key(&fact.name),
                    _ => false,
                }
        });
    let current = if moved { to } else { from };
    let absent = if moved { from } else { to };
    let mut previous = Catalog::default();
    for original in &catalog.0 {
        let mut fact = original.clone();
        let owner = &fact.table == current;
        if owner {
            if fact.kind == "table" {
                if fact.name != fact.table {
                    return Err(invalid());
                }
                fact.name.clone_from(from);
            }
            fact.table.clone_from(from);
        }
        let mut rename_index = fact.kind == "index";
        if matches!(fact.kind, "member" | "foreign") {
            let mut values: Vec<Value> = serde_json::from_str(&fact.detail)?;
            if values.get(2).is_none() || values[2] == *absent {
                return Err(invalid());
            }
            // Inbound FKs, including self references, follow a table and
            // its parent key. The local symbol and column names stay intact.
            if moved && values[2] == *to {
                values[2] = Value::String(from.clone());
                if renamed
                    && fact.kind == "foreign"
                    && let Some(key) = values.get(3).and_then(Value::as_str)
                {
                    if let Some(old) = plan.indexes.get(key) {
                        values[3] = Value::String(old.clone());
                    } else if plan.indexes.values().any(|old| old == key) {
                        return Err(invalid());
                    }
                }
            }
            rename_index = fact.kind == "member" && values[2].is_null();
            fact.detail = serde_json::to_string(&values)?;
        } else if renamed && owner && fact.kind == "constraint" {
            let meta: Value = serde_json::from_str(&fact.detail)?;
            if meta[0] == "CHECK" {
                fact.name = plan.checks.get(&fact.name).ok_or_else(invalid)?.clone();
            }
            rename_index = meta[0] == "UNIQUE";
        }
        // An explicitly named FK may share a name with its support index.
        // Only the latter (and its UNIQUE member metadata) changes name.
        if renamed && owner && rename_index {
            if let Some(old) = plan.indexes.get(&fact.name) {
                fact.name.clone_from(old);
            } else if plan.indexes.values().any(|old| old == &fact.name) {
                return Err(invalid());
            }
        }
        if owner && let Some(normalized) = stable_minimum(&fact) {
            fact = normalized;
        }
        if !previous.0.insert(fact) {
            return Err(invalid());
        }
    }
    // During the maintenance window also bind the next key, before either
    // implicit commit. The normal applied checksum must remain data-independent.
    let proof = if plan.auto_increment {
        let next = next_key(conn, current).await?;
        super::super::digest(&serde_json::to_vec(&(&previous.0, next))?)
    } else {
        previous.hash()?
    };
    Ok((proof, if plan.rekey { renamed } else { moved }))
}

pub(super) async fn check_owners(
    conn: &mut MySqlConnection,
    batch: &super::super::Batch,
) -> Result<()> {
    for owner in &batch.owners {
        if sqlx::query(sqlx::AssertSqlSafe(owner.probe.as_str()))
            .bind(&owner.to)
            .fetch_optional(&mut *conn)
            .await?
            .is_some()
        {
            return Err(Error::Schema(format!(
                "file owners already exist at {}",
                owner.to
            )));
        }
    }
    Ok(())
}
