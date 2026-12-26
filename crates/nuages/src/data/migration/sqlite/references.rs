//! Rebuilds require foreign_keys=OFF for the entire writer transaction.
//! Restore immediate checks during historical DML without enabling SQLite's
//! implicit DELETE actions when the schema editor later replaces a table.
use super::{AssertSqlSafe, BTreeSet, Error, Result, Schema, SqliteConnection, ident};

/// Guard only tables writable by this handler. Other historical models
/// still matter as targets of outgoing references and as incoming children.
pub(super) async fn install(
    conn: &mut SqliteConnection,
    schema: &Schema,
    models: &[String],
) -> Result<Vec<String>> {
    let writable = models
        .iter()
        .map(|model| schema.models[model].name.as_str())
        .collect::<BTreeSet<_>>();
    let mut names = Vec::new();
    for table in schema.models.values() {
        for field in table.columns.iter().filter(|field| field.kind.is_ref()) {
            let target = field.target.as_deref().ok_or(Error::Internal)?;
            let child = ident(&table.name);
            let parent = ident(target);
            let key = ident(&field.name);
            let scope = schema.scope_pair(table, field)?;
            if writable.contains(table.name.as_str()) {
                // Check AFTER so an auto-generated key or a row referring to
                // itself is already visible to the primary-key lookup.
                let mut columns = key.clone();
                let mut lookup = format!("p.id = NEW.{key}");
                if let Some((local, remote)) = scope {
                    columns.push_str(&format!(", {}", ident(local)));
                    lookup.push_str(&format!(" AND p.{} = NEW.{}", ident(remote), ident(local)));
                }
                let missing = format!(
                    "NEW.{key} IS NOT NULL AND NOT EXISTS (SELECT 1 FROM main.{parent} AS p WHERE {lookup})"
                );
                for action in ["INSERT".to_owned(), format!("UPDATE OF {columns}")] {
                    guard(conn, &mut names, &child, &action, &missing).await?;
                }
            }
            // IDs cannot be updated, but the other half of a scoped parent
            // key can move. Check its old pair, including out-of-program
            // children. An updated self-reference now belongs to the new pair.
            if writable.contains(target)
                && let Some((local, remote)) = scope
            {
                let owner = ident(remote);
                let referenced = format!(
                    "OLD.{owner} IS NOT NEW.{owner} AND EXISTS (SELECT 1 FROM main.{child} AS c WHERE c.{} = OLD.{owner} AND c.{key} = OLD.id)",
                    ident(local)
                );
                guard(
                    conn,
                    &mut names,
                    &parent,
                    &format!("UPDATE OF {owner}"),
                    &referenced,
                )
                .await?;
            }
        }
    }
    Ok(names)
}

async fn guard(
    conn: &mut SqliteConnection,
    names: &mut Vec<String>,
    table: &str,
    action: &str,
    condition: &str,
) -> Result<()> {
    let name = ident(&format!("nuages_data_fk_{}", names.len()));
    // ABORT undoes this statement before control returns to the handler.
    // Use the same error as SQLite's own RESTRICT triggers.
    let sql = format!(
        "CREATE TEMP TRIGGER {name} AFTER {action} ON main.{table} WHEN {condition}
         BEGIN SELECT RAISE(ABORT, 'FOREIGN KEY constraint failed'); END"
    );
    sqlx::query(AssertSqlSafe(sql)).execute(conn).await?;
    names.push(name);
    Ok(())
}
