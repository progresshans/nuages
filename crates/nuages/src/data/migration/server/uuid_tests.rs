use super::super::uuid_tests::{current, original};
use super::{Dialect, Plan, Result, plan::validate_mysql_keys};
use tempfile::tempdir;

#[test]
fn server_plans_keep_integer_history_and_matching_uuid_columns() -> Result<()> {
    for driver in [Dialect::Postgres, Dialect::MySql] {
        let root = tempdir()?;
        let old = original(root.path());
        old.make()?;
        let original_plan = Plan::compile(old.ready()?, driver)?;
        let all = current(root.path());
        all.make()?;
        let full_plan = Plan::compile(all.ready()?, driver)?;
        let first = &full_plan.batches[0];
        assert_eq!(first.checksum, original_plan.batches[0].checksum);
        assert_eq!(first.ddl_checksum, original_plan.batches[0].ddl_checksum);
        let sql = full_plan.batches[1]
            .steps
            .iter()
            .map(|s| s.sql.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let storage = if driver == Dialect::MySql {
            assert!(sql.contains("REGEXP_LIKE("));
            "VARCHAR(36) COLLATE utf8mb4_0900_bin"
        } else {
            assert!(sql.contains(" ~ '^[0-9a-f]"));
            "TEXT COLLATE \"C\""
        };
        assert!(sql.contains(&format!("\"id\" {storage} PRIMARY KEY")));
        assert!(sql.contains(&format!("ADD COLUMN \"venue_id\" {storage}")));
        assert!(sql.contains(
            "FOREIGN KEY (\"venue_id\") REFERENCES \"uuid_venue\" (id) ON DELETE SET NULL"
        ));
        assert!(sql.contains("FOREIGN KEY (\"parent_id\") REFERENCES \"uuid_venue\" (id)"));
        assert!(sql.contains("FOREIGN KEY (\"event_id\") REFERENCES \"uuid_event\" (id)"));
        assert!(sql.contains(
            "FOREIGN KEY (\"org_id\", \"stage_id\") REFERENCES \"uuid_stage\" (\"owner_id\", id)"
        ));
    }
    Ok(())
}

#[test]
fn mysql_counts_uuid_keys_and_references_at_the_full_index_boundary() -> Result<()> {
    let dir = tempdir()?;
    let mut schema = current(dir.path()).schema()?;
    let stage = schema.models.get_mut("tickets.Stage").unwrap();
    for column in ["owner_id", "id"] {
        stage.unique = vec![vec![column.into(), "code".into()]];
        // utf8mb4 reserves four bytes each for the 36 UUID characters
        // and the entire text value. A prefix index would change equality.
        for (length, fits) in [(732, true), (733, false)] {
            stage
                .columns
                .iter_mut()
                .find(|c| c.name == "code")
                .unwrap()
                .max_len = Some(length);
            assert_eq!(validate_mysql_keys(stage).is_ok(), fits);
        }
    }
    Ok(())
}
