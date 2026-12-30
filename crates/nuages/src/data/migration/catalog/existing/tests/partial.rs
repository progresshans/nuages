//! Only the two declared columns of the six-column catalog may be read.
use super::*;
use crate::data::{CursorKey, DraftStatus, catalog};

#[derive(Model)]
#[model(name = "legacy.Code", table = "legacy_codes")]
struct Code {
    id: Key<Self>,
    #[column(max_len = 24)]
    code: String,
}

#[derive(Model)]
#[model(name = "legacy.Pair", table = "legacy_pair")]
struct Pair {
    id: Key<Self>,
    code: String,
}

pub(super) async fn exercise(pool: &Pool, project: &Project) -> Result<()> {
    for statement in [
        "CREATE TABLE legacy_codes (
             id BIGINT NOT NULL PRIMARY KEY, code VARCHAR(24) NOT NULL, active BOOLEAN NOT NULL,
             amount DECIMAL(12,2), sold_at TIMESTAMP NULL, unit_id BIGINT NOT NULL)",
        "INSERT INTO legacy_codes VALUES (1, 'SKU-A', TRUE, 14.25, NULL, 31)",
        "CREATE TABLE legacy_pair (
             id BIGINT NOT NULL, code VARCHAR(24) NOT NULL, branch BIGINT NOT NULL,
             PRIMARY KEY(id, branch))",
    ] {
        db::query(statement).execute(pool).await?;
    }
    let draft = project
        .inspect_db_report(&[
            "legacy_codes",
            "legacy_pair",
            "legacy_publisher",
            "no_such_table",
        ])
        .await?;
    let table = |name: &str| {
        draft
            .tables
            .iter()
            .find(|t| t.table.as_deref() == Some(name))
            .unwrap()
    };
    assert_eq!(draft.tables.len(), 4);
    let codes = table("legacy_codes");
    assert_eq!(codes.status, DraftStatus::Partial);
    assert_eq!(codes.columns[1].scalar, Some("String"));
    assert_eq!(codes.columns[3].issue.unwrap().code, "decimal_encoding");
    assert!(codes.columns[3].storage.ends_with("(12,2)"));
    assert_eq!(codes.columns[4].issue.unwrap().code, "temporal_encoding");
    assert_eq!(table("legacy_publisher").status, DraftStatus::Generated);
    assert_eq!(table("legacy_pair").status, DraftStatus::Skipped);
    assert_eq!(table("legacy_pair").issue.unwrap().code, "primary_key");
    assert_eq!(table("no_such_table").issue.unwrap().code, "missing_table");
    assert!(draft.source.contains("LegacyPublisher") && !draft.source.contains("LegacyCodes"));
    assert!(!serde_json::to_string(&draft)?.contains("SKU-A"));
    match pool.dialect() {
        db::Dialect::Postgres => assert_eq!(codes.columns[2].issue.unwrap().code, "native_boolean"),
        db::Dialect::MySql => {
            assert_eq!(codes.columns[2].scalar, Some("i64"));
            assert_eq!(codes.columns[2].caution.unwrap().code, "integer_or_flag");
        }
        db::Dialect::Sqlite => assert_eq!(codes.columns[2].scalar, Some("bool")),
    }
    let before = catalog::read(pool).await?;
    let strict = project.existing().model::<Code>();
    assert_eq!(strict.compare().await?.differences.len(), 4);
    let blocked: Result<()> = strict
        .read(async |_| panic!("strict model did not match"))
        .await;
    assert!(matches!(blocked, Err(Error::Schema(_))));
    assert!(
        !project
            .existing()
            .partial::<Pair>()
            .compare()
            .await?
            .is_compatible()
    );
    // Marking one declaration partial must never change the others.
    let mixed = project
        .existing()
        .partial::<Code>()
        .model::<LegacyPublisher>()
        .model::<Alias>()
        .compare()
        .await?;
    assert!(
        mixed
            .differences
            .iter()
            .any(|s| s.contains("legacy_book: unexpected column"))
    );
    assert_eq!(mixed.omitted_columns.len(), 1);

    let codes = project.existing().partial::<Code>();
    let comparison = codes.compare().await?;
    assert!(comparison.is_compatible(), "{comparison:?}");
    assert_eq!(
        comparison.omitted_columns["legacy_codes"],
        ["active", "amount", "sold_at", "unit_id"]
    );
    let row = codes
        .read(async |tx| {
            assert!(tx.is_read_only());
            let c = Code::cols();
            let query = Code::query()
                .filter_expr(c.code.eq("SKU-A"))
                .order_by_expr(c.id.asc());
            let preview = tx.preview_all(&query)?;
            assert!(!preview.sql.contains('*') && !preview.sql.contains("amount"));
            let rows = query.project((c.id, c.code)).all(tx).await?;
            let page = tx
                .cursor_page(&query, &CursorKey::generate()?, None, 1)
                .await?;
            assert_eq!(page.items[0].code, "SKU-A");
            assert!(page.next.is_none());
            forbidden(tx.lock_one(&query).await);
            forbidden(tx.insert(vec![c.code.set("B".into())]).await);
            forbidden(
                tx.update_where(&query, vec![c.code.set("new".into())])
                    .await,
            );
            forbidden(tx.delete_where(&query).await);
            forbidden(tx.count(&LegacyBook::query()).await);
            Ok(rows)
        })
        .await?;
    assert_eq!(row, [(Key::<Code>::new(1)?, "SKU-A".into())]);
    assert!(!project.has_direct_access::<Code>());
    assert_eq!(before, catalog::read(pool).await?);
    assert_eq!(db::query_scalar::<i64>("SELECT COUNT(*) FROM legacy_codes
        WHERE id=1 AND code='SKU-A' AND active=TRUE AND amount=14.25 AND sold_at IS NULL AND unit_id=31")
        .fetch_one(pool).await?,1);
    db::query("ALTER TABLE legacy_codes RENAME COLUMN code TO old_code")
        .execute(pool)
        .await?;
    let after: Result<()> = codes
        .read(async |_| panic!("missing declared column"))
        .await;
    assert!(matches!(after, Err(Error::Schema(_))));
    Ok(())
}
