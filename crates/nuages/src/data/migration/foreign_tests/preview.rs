//! Cross-engine dry inspection with overlapping cascades and a cycle.
use super::{Error, Key, Migrations, Model, Pool, Ref, Result, db};
use crate::data::{ObjectId, UuidKey, UuidRef};
use serde_json::Value;

#[derive(Model)]
#[model(name = "impact.Root", table = "impact_root")]
struct Root {
    id: Key<Self>,
    notes: String,
    #[column(on_delete=Cascade)]
    next: Option<Ref<Root>>,
}

#[derive(Model)]
#[model(name = "impact.Batch", table = "impact_batch")]
struct Batch {
    id: UuidKey<Self>,
    #[column(on_delete=Cascade)]
    origin: Ref<Root>,
    #[column(on_delete=Cascade)]
    destination: Ref<Root>,
}

#[derive(Model)]
#[model(name = "impact.Item", table = "impact_item")]
struct Item {
    id: Key<Self>,
    #[column(on_delete=Cascade)]
    batch: UuidRef<Batch>,
}

#[derive(Model)]
#[model(name = "impact.Receipt", table = "impact_receipt")]
struct Receipt {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    source: Ref<Root>,
    #[column(on_delete=SetNull)]
    batch: Option<UuidRef<Batch>>,
}

const AUDIT: &str = "operator-fixture-private-notes";
const FIRST: &str = "7320d4fb-1420-4785-8df4-89bfde9a4044";
const SECOND: &str = "2bd64a21-0f2b-42c3-b879-f2199c2103d6";
const OTHER: &str = "201ecf4e-e966-47d5-a434-623797b11b90";

async fn state(pool: &Pool) -> Result<(Vec<(String, i64, i64)>, Vec<(i64, String)>, String)> {
    let batches = db::query_as("SELECT id,origin_id,destination_id FROM impact_batch ORDER BY id")
        .fetch_all(pool)
        .await?;
    let receipts = db::query_as("SELECT source_id,batch_id FROM impact_receipt ORDER BY id")
        .fetch_all(pool)
        .await?;
    let latest =
        db::query_scalar("SELECT checksum FROM nuages_migrations ORDER BY id DESC LIMIT 1")
            .fetch_one(pool)
            .await?;
    Ok((batches, receipts, latest))
}

fn edge(report: &Value, child: &str, column: &str, action: &str, direct: u64, indirect: u64) {
    let hit = report["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["child"] == child && r["column"] == column)
        .unwrap();
    assert_eq!(hit["on_delete"], action);
    assert_eq!(hit["direct_rows"], direct);
    assert_eq!(hit["via_cascade_rows"], indirect);
}

pub(super) async fn exercise(pool: &Pool, base: &Migrations) -> Result<Migrations> {
    let all = base
        .clone()
        .model::<Root>()
        .model::<Batch>()
        .model::<Item>()
        .model::<Receipt>();
    all.make()?;
    // Refuse a pending declaration, even if the requested row is in another table.
    assert!(
        all.delete_impact(pool, "impact.Root", "1".parse()?)
            .await
            .is_err()
    );
    pool.migrate(&all, "apply").await?;
    db::query("INSERT INTO impact_root(notes) VALUES(?),('other')")
        .bind(AUDIT)
        .execute(pool)
        .await?;
    let first: i64 = db::query_scalar("SELECT MIN(id) FROM impact_root")
        .fetch_one(pool)
        .await?;
    let second: i64 = db::query_scalar("SELECT MAX(id) FROM impact_root")
        .fetch_one(pool)
        .await?;
    db::query("UPDATE impact_root SET next_id=id WHERE id=?")
        .bind(first)
        .execute(pool)
        .await?;
    for (batch, src, dest) in [
        (FIRST, first, first),
        (SECOND, first, second),
        (OTHER, second, second),
    ] {
        db::query("INSERT INTO impact_batch(id,origin_id,destination_id) VALUES(?,?,?)")
            .bind(batch)
            .bind(src)
            .bind(dest)
            .execute(pool)
            .await?;
        db::query("INSERT INTO impact_item(batch_id) VALUES(?)")
            .bind(batch)
            .execute(pool)
            .await?;
        db::query("INSERT INTO impact_receipt(source_id,batch_id) VALUES(?,?)")
            .bind(src)
            .bind(batch)
            .execute(pool)
            .await?;
    }
    let start = state(pool).await?;
    let target = ObjectId::Integer(Key::new(first)?);
    let preview = serde_json::to_value(all.delete_impact(pool, "impact.Root", target).await?)?;
    assert_eq!(preview["preview_only"], true);
    assert_eq!(preview["authorization_checked"], false);
    assert_eq!(preview["cascade_rows"], 4); // Two batches, two items. Never the root itself.
    edge(&preview, "impact.Root", "next_id", "Cascade", 1, 0);
    edge(&preview, "impact.Batch", "origin_id", "Cascade", 2, 0);
    edge(&preview, "impact.Batch", "destination_id", "Cascade", 1, 0);
    edge(&preview, "impact.Item", "batch_id", "Cascade", 0, 2);
    edge(&preview, "impact.Receipt", "source_id", "Restrict", 2, 0);
    edge(&preview, "impact.Receipt", "batch_id", "SetNull", 0, 2);
    let serialized = preview.to_string();
    for value in [AUDIT, FIRST, SECOND, OTHER] {
        assert!(!serialized.contains(value));
    }
    let child = serde_json::to_value(
        all.delete_impact(pool, "impact.Batch", FIRST.parse()?)
            .await?,
    )?;
    assert_eq!(child["cascade_rows"], 1);
    edge(&child, "impact.Receipt", "batch_id", "SetNull", 1, 0);
    assert!(matches!(
        all.delete_impact(pool, "impact.Batch", target).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        all.delete_impact(pool, "impact.Root", "99999".parse()?)
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        all.delete_impact(pool, "nuages_user", target).await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(state(pool).await?, start);
    pool.migrate(&all, "check").await?;
    Ok(all)
}
