//! CHECK names commit to the full model expression. Verify the catalog before
//! it is accepted as either side of a reversible ALTER, including a restart
//! after CREATE TABLE and before the migration journal update.
use super::super::super::checks::check_name;
use crate::{Error, Result};

pub(super) fn canonical(table: &str, name: &str, detail: &str) -> Result<String> {
    let invalid = || {
        Error::Schema(format!(
            "unexpected or unenforced MySQL CHECK {table}.{name}. Restore the declared constraint before retrying"
        ))
    };
    let [kind, enforced, expression]: [String; 3] =
        serde_json::from_str(detail).map_err(|_| invalid())?;
    if kind != "CHECK" || enforced != "YES" {
        return Err(invalid());
    }
    let sql = normalized(&expression).ok_or_else(invalid)?;
    if check_name(table, &sql) != name {
        return Err(invalid());
    }
    // Only the new nuages_ck_ namespace uses this representation.
    Ok(serde_json::to_string(&(kind, enforced, sql))?)
}

pub(super) fn normalized(expression: &str) -> Option<String> {
    if expression.contains(['"', '\'', '\\']) {
        return None;
    }
    // MySQL prints identifiers with backticks and can turn -(3) into -3
    // when the table is altered again. Only recognize a signed i64 literal.
    // Keep every comparison, column, parenthesis and Boolean operator.
    let mut sql = String::new();
    let mut rest = expression;
    while let Some((before, tail)) = rest.split_once("-(") {
        let (digits, after) = tail.split_once(')')?;
        let n: i64 = format!("-{digits}").parse().ok()?;
        if n >= 0 || digits != n.unsigned_abs().to_string() {
            return None;
        }
        sql.push_str(before);
        sql.push_str(&n.to_string());
        rest = after;
    }
    sql.push_str(rest);
    Some(sql.replace('`', "\""))
}

#[test]
fn check_recovery_requires_the_declared_comparisons_and_enforcement() -> Result<()> {
    let name = check_name("charges", r#"(("units" >= -3) and ("units" <= "maximum"))"#);
    let inspect = |enforced: &str, clause: &str| {
        canonical(
            "charges",
            &name,
            &serde_json::json!(["CHECK", enforced, clause]).to_string(),
        )
    };
    let original = "((`units` >= -(3)) and (`units` <= `maximum`))";
    let restored = "((`units` >= -3) and (`units` <= `maximum`))";
    assert_eq!(inspect("YES", original)?, inspect("YES", restored)?);
    assert!(inspect("NO", original).is_err());
    for altered in [
        restored.replace("-3", "-4"),
        restored.replace(" and ", " or "),
        restored.replace("maximum", "other"),
        format!("({restored} or 1)"),
    ] {
        assert!(inspect("YES", &altered).is_err());
    }
    Ok(())
}
