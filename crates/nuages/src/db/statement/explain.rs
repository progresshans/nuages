//! Retain structural metadata only. Even a parameterized EXPLAIN can include
//! evaluated values in conditions, sort expressions, and optimizer messages.
use super::Statement;
use crate::{
    Error, Result,
    db::{Conn, Dialect, Row},
};

/// A planner estimate produced by one bound EXPLAIN, without ANALYZE.
/// Node order and operation names depend on the engine and its statistics.
/// Plans reveal schema names and may reveal selectivity. Keep them in trusted
/// developer tools, outside public responses and automatic request logs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct QueryPlan {
    pub bind_count: usize,
    pub nodes: Vec<PlanNode>,
}

/// A flat summary in engine order. PostgreSQL nodes are in pre-order.
/// Conditions, expressions, arguments and the raw plan are never included.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PlanNode {
    /// SQLite action, PostgreSQL node type, or MySQL access type/extra step.
    pub operation: String,
    /// Table name or alias, when the engine provides one.
    pub table: Option<String>,
    pub index: Option<String>,
    /// PostgreSQL output rows or MySQL rows examined per scan. SQLite does
    /// not report this in EXPLAIN QUERY PLAN. This is not a measured count.
    pub estimated_rows: Option<u64>,
}

impl Statement {
    // Only called on ORM-compiled reads. Keep the original SQL and values
    // together until execution, with the normal deadline and error handling.
    pub(crate) async fn explain(mut self, conn: &mut Conn) -> Result<QueryPlan> {
        let prefix = match conn.dialect() {
            Dialect::Sqlite => "EXPLAIN QUERY PLAN ",
            Dialect::Postgres => "EXPLAIN (FORMAT JSON) ",
            Dialect::MySql => "EXPLAIN FORMAT=TRADITIONAL ",
        };
        self.text.to_mut().insert_str(0, prefix);
        let bind_count = self.bind_count();
        let mut nodes = Vec::new();
        for row in self.fetch_all(conn).await? {
            match row {
                #[cfg(feature = "sqlite")]
                Row::Sqlite(row) => {
                    use sqlx::Row as _;
                    nodes.push(sqlite(row.try_get("detail")?));
                }
                #[cfg(feature = "postgres")]
                Row::Postgres(row) => {
                    use sqlx::Row as _;
                    // FORMAT JSON returns a PostgreSQL json value, not jsonb.
                    let bytes = row.try_get_raw(0)?.as_bytes().map_err(|_| Error::Storage)?;
                    let value: serde_json::Value =
                        serde_json::from_slice(bytes).map_err(|_| Error::Storage)?;
                    postgres(&value[0]["Plan"], &mut nodes)?;
                }
                #[cfg(feature = "mysql")]
                Row::MySql(row) => mysql(row, &mut nodes)?,
            }
        }
        if nodes.is_empty() {
            return Err(Error::Storage);
        }
        Ok(QueryPlan { bind_count, nodes })
    }
}

#[cfg(feature = "sqlite")]
fn sqlite(detail: &str) -> PlanNode {
    // SQLite's detail column is free-form. Only extract known operations
    // and simple identifiers. Do not return an unknown detail verbatim.
    let identifier = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            .then(|| s.to_owned())
    };
    let mut words = detail.split_ascii_whitespace();
    let mut table = None;
    let mut index = None;
    let operation = match words.next() {
        Some(action @ ("SCAN" | "SEARCH")) => {
            table = words.next().and_then(identifier);
            if let Some((_, via)) = detail.split_once(" USING ") {
                let via = via.strip_prefix("COVERING ").unwrap_or(via);
                if let Some(key) = via.strip_prefix("INDEX ") {
                    index = key.split_ascii_whitespace().next().and_then(identifier);
                } else if via.starts_with("INTEGER PRIMARY KEY ") {
                    index = Some("INTEGER PRIMARY KEY".into());
                } else if via.starts_with("AUTOMATIC ") {
                    index = Some("AUTOMATIC".into());
                }
            }
            action
        }
        _ => [
            "USE TEMP B-TREE FOR ORDER BY",
            "USE TEMP B-TREE FOR GROUP BY",
            "USE TEMP B-TREE FOR DISTINCT",
            "USE TEMP B-TREE",
            "CORRELATED SCALAR SUBQUERY",
            "SCALAR SUBQUERY",
            "COMPOUND QUERY",
            "MULTI-INDEX OR",
            "MATERIALIZE",
            "CO-ROUTINE",
            "UNION ALL",
            "UNION",
            "INTERSECT",
            "EXCEPT",
            "MERGE",
        ]
        .into_iter()
        .find(|op| detail.starts_with(op))
        .unwrap_or("OTHER"),
    };
    PlanNode {
        operation: operation.into(),
        table,
        index,
        estimated_rows: None,
    }
}

#[cfg(feature = "postgres")]
fn postgres(plan: &serde_json::Value, nodes: &mut Vec<PlanNode>) -> Result<()> {
    nodes.push(PlanNode {
        operation: plan["Node Type"].as_str().ok_or(Error::Storage)?.to_owned(),
        table: plan["Relation Name"].as_str().map(str::to_owned),
        index: plan["Index Name"].as_str().map(str::to_owned),
        estimated_rows: plan["Plan Rows"].as_u64(),
    });
    if let Some(children) = plan["Plans"].as_array() {
        for child in children {
            postgres(child, nodes)?;
        }
    }
    Ok(())
}

#[cfg(feature = "mysql")]
fn mysql(row: sqlx::mysql::MySqlRow, nodes: &mut Vec<PlanNode>) -> Result<()> {
    use sqlx::Row as _;
    // A constant result or an impossible predicate may have no table.
    let access: Option<String> = row.try_get("type")?;
    nodes.push(PlanNode {
        operation: access.unwrap_or_else(|| "Result".into()),
        table: row.try_get("table")?,
        index: row.try_get("key")?,
        estimated_rows: row.try_get("rows")?,
    });
    if let Some(extra) = row.try_get::<Option<&str>, _>("Extra")? {
        for step in ["Using temporary", "Using filesort"] {
            if extra.contains(step) {
                nodes.push(PlanNode {
                    operation: step.into(),
                    table: None,
                    index: None,
                    estimated_rows: None,
                });
            }
        }
    }
    Ok(())
}
