//! DROP leaves no object to stamp. Journal a projection of the surviving
//! catalog before the implicit commit. At restart an intact object must
//! still match the previous applied catalog; an absent one is accepted only
//! when every remaining definition and the next key match the projection.
use super::super::{digest, plan::DroppedColumn};
use super::{Catalog, Error, Fact, Result, Step, Target, next_key, stable_minimum};
use serde_json::Value;
use sqlx::MySqlConnection;

impl DroppedColumn {
    fn removes(&self, fact: &Fact) -> Result<bool> {
        let foreign = self.foreign.as_ref() == Some(&fact.name);
        let index = self.index.as_ref() == Some(&fact.name);
        let unique = self.unique && index;
        // A renamed FK symbol can be identical to another index name.
        // Filter by both object type and identifier.
        Ok(match fact.kind {
            "column" => fact.name == self.name,
            "index" => index,
            "foreign" => foreign,
            "constraint" => {
                let detail: Value = serde_json::from_str(&fact.detail)?;
                match detail[0].as_str() {
                    Some("CHECK") => self.check.as_ref() == Some(&fact.name),
                    Some("FOREIGN KEY") => foreign,
                    Some("UNIQUE") => unique,
                    _ => false,
                }
            }
            "member" => {
                let detail: Value = serde_json::from_str(&fact.detail)?;
                if detail[2].is_null() { unique } else { foreign }
            }
            _ => false,
        })
    }
}

pub(super) async fn checkpoint(
    conn: &mut MySqlConnection,
    step: &Step,
    catalog: &Catalog,
) -> Result<(String, bool)> {
    let column = match &step.target {
        Target::DropTable => {
            let mut projected = Catalog::default();
            projected
                .0
                .extend(catalog.0.iter().filter(|f| f.table != step.table).cloned());
            return Ok((projected.hash()?, projected.0.len() == catalog.0.len()));
        }
        Target::DropColumn(column) => column,
        _ => return Err(Error::Internal),
    };
    let ordinal = catalog
        .0
        .iter()
        .find(|f| f.table == step.table && f.kind == "column" && f.name == column.name)
        .map(|fact| -> Result<u64> {
            let detail: Value = serde_json::from_str(&fact.detail)?;
            detail[2].as_u64().ok_or(Error::Storage)
        })
        .transpose()?;
    let mut survivors = Catalog::default();
    for fact in &catalog.0 {
        if fact.table != step.table {
            survivors.0.insert(fact.clone());
            continue;
        }
        if ordinal.is_some() && column.removes(fact)? {
            continue;
        }
        let mut current = stable_minimum(fact).unwrap_or_else(|| fact.clone());
        // INFORMATION_SCHEMA ordinals after a dropped column shift by one.
        // Preserve order and all other properties, including default values.
        if fact.kind == "column" {
            let mut detail: Value = serde_json::from_str(&current.detail)?;
            let position = detail[2].as_u64().ok_or(Error::Storage)?;
            if ordinal.is_some_and(|old| position > old) {
                detail[2] = Value::from(position - 1);
            }
            current.detail = serde_json::to_string(&detail)?;
        }
        survivors.0.insert(current);
    }
    let proof = if column.auto_increment {
        let next = next_key(conn, &step.table).await?;
        digest(&serde_json::to_vec(&(&survivors.0, next))?)
    } else {
        survivors.hash()?
    };
    Ok((proof, ordinal.is_none()))
}
