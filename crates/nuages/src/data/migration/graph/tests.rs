use super::super::tests::{Extended, Tag, legacy};
use super::{AppMigration, MigrationId, Migrations};
use crate::{
    Result,
    data::{DataMigration, Key, Model, Ref, Upgrade},
};
use std::fs;
use tempfile::tempdir;

#[derive(Model)]
#[model(name = "orders.Line", table = "graph_line")]
struct Line {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    tag: Ref<Tag>,
    amount: i64,
}

#[derive(Model)]
#[model(name = "orders.Line", table = "graph_line")]
struct Renamed {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    tag: Ref<Tag>,
    units: i64,
}

#[derive(Model)]
#[model(name = "catalog.Label", table = "graph_label")]
struct Label {
    id: Key<Self>,
    title: String,
}

#[derive(Model)]
#[model(name = "alerts.Alert", table = "graph_alert")]
struct Alert {
    id: Key<Self>,
    title: String,
}

fn names(nodes: &[&super::MigrationNode]) -> Vec<String> {
    nodes.iter().map(|node| node.id.to_string()).collect()
}

#[test]
fn graph_follows_references_programs_and_explicit_edges_without_unrelated_apps() -> Result<()> {
    let dir = tempdir()?;
    let storage = Migrations::new(dir.path())
        .model::<Line>()
        .model::<Tag>()
        .model::<Alert>()
        .data_migration(DataMigration::new(
            "catalog.seed",
            1,
            &["catalog.Tag"],
            |_| Box::pin(async { Ok(()) }),
        ))
        .data_migration(
            DataMigration::new("orders.link", 1, &["orders.Line"], |_| {
                Box::pin(async { Ok(()) })
            })
            .requires("catalog.seed", 1),
        );
    let order = AppMigration::new("orders", "line");
    assert!(storage.make_app(&order).is_err());
    let tag = AppMigration::new("catalog", "initial");
    let preview = storage.preview_app(&tag)?.unwrap();
    assert!(!dir.path().join("apps").exists());
    let first = storage.make_app(&tag)?.unwrap();
    assert!(!fs::read_to_string(first)?.contains("orders.Line"));
    storage.make_app(&order)?;
    storage.make_app(&AppMigration::new("alerts", "initial"))?;
    storage.make_app(&AppMigration::new("catalog", "seed").data("catalog.seed", 1))?;
    storage.make_app(&AppMigration::new("orders", "link").data("orders.link", 1))?;
    storage.check_history()?;
    let graph = storage.graph()?;
    assert!(graph.prefix.is_none());
    assert_eq!(graph.nodes[0].id.to_string(), "alerts.initial");
    assert_eq!(graph.nodes[1].checksum, preview.checksum);
    assert_eq!(
        names(&graph.plan("orders", "line", false)?),
        ["catalog.initial", "orders.line"]
    );
    assert_eq!(
        names(&graph.plan("orders", "link", false)?),
        [
            "catalog.initial",
            "catalog.seed",
            "orders.line",
            "orders.link"
        ]
    );
    assert_eq!(
        names(&graph.plan("catalog", "initial", true)?),
        [
            "orders.link",
            "orders.line",
            "catalog.seed",
            "catalog.initial"
        ]
    );
    assert!(graph.plan("catalog", "unknown", true).is_err());
    let other = storage.model::<Label>();
    let spec = AppMigration::new("catalog", "label").depends_on("alerts", "initial");
    other.make_app(&spec)?;
    assert_eq!(
        names(&other.graph()?.plan("catalog", "label", false)?),
        [
            "alerts.initial",
            "catalog.initial",
            "catalog.seed",
            "catalog.label"
        ]
    );
    assert!(other.make_app(&spec).is_err());
    assert!(other.through(1).is_err());
    Ok(())
}

#[test]
fn graph_rollout_binds_every_source_file_and_validates_only_numbered_positions() -> Result<()> {
    use super::MigrationPoint;
    let dir = tempdir()?;
    legacy(dir.path())?;
    let original = Migrations::new(dir.path()).model::<Tag>();
    let expanded = Migrations::new(dir.path()).model::<Extended>();
    let add = expanded
        .make_app(&AppMigration::new("catalog", "fields"))?
        .unwrap();
    let plan = expanded.rollout_from(1)?;
    assert!(plan.allows_old_http);
    assert_eq!(
        plan.steps[0].app_migration.as_ref().unwrap().to_string(),
        "catalog.fields"
    );
    let checksum = plan.through_checksum.unwrap();
    original.expanded_history(&MigrationPoint::Number(1), &checksum)?;
    // The endpoint is now an app. A valid logical position is not an app identity.
    assert!(expanded.rollout_from(2).is_err());
    let fields = "catalog.fields".parse::<MigrationId>()?;
    assert!(expanded.rollout_from(fields.clone())?.steps.is_empty());
    assert!(expanded.rollout_from([fields.clone(), fields]).is_err());
    assert!(
        expanded
            .rollout_from("none.here".parse::<MigrationId>()?)
            .is_err()
    );
    for invalid in ["", "app.", "app.a,", "1,app.a", ",app.a", "dir/one.two"] {
        assert!(invalid.parse::<MigrationPoint>().is_err());
    }

    let next = expanded.model::<Alert>();
    let alert = next
        .make_app(&AppMigration::new("alerts", "notice"))?
        .unwrap();
    let old = original.model::<Alert>();
    let start = "alerts.notice".parse::<MigrationPoint>()?;
    let plan = next.rollout_from(start.clone())?;
    assert!(plan.allows_old_http);
    let pin = plan.through_checksum.unwrap();
    assert_ne!(pin, checksum);
    assert_ne!(pin, next.rollout_from(1)?.through_checksum.unwrap());
    let last = fs::read(&add)?;
    old.expanded_history(&start, &pin)?;
    // The final app file is byte-identical. Altering an independent source
    // must still invalidate the reviewed pin.
    let mut bytes = fs::read(&alert)?;
    bytes.push(b' ');
    fs::write(alert, bytes)?;
    assert_eq!(fs::read(add)?, last);
    let replacement = next.rollout_from(start.clone())?.through_checksum.unwrap();
    assert_ne!(pin, replacement);
    assert!(old.expanded_history(&start, &pin).is_err());
    Ok(())
}

#[test]
fn missing_cyclic_or_checksum_changed_edges_are_reported_before_replay() -> Result<()> {
    let dir = tempdir()?;
    let storage = Migrations::new(dir.path()).model::<Tag>().model::<Line>();
    for id in ["a.b.c", "app.", ".bad", "../a.b", "app.a/b"] {
        assert!(id.parse::<MigrationId>().is_err());
    }
    assert!(
        storage
            .make_app(&AppMigration::new("catalog", "first").depends_on("orders", "missing"))
            .is_err()
    );
    let parent = storage
        .make_app(&AppMigration::new("catalog", "first"))?
        .unwrap();
    let child = storage
        .make_app(&AppMigration::new("orders", "first"))?
        .unwrap();
    let original = fs::read(&parent)?;
    let original_child = fs::read(&child)?;
    let mut value: serde_json::Value = serde_json::from_slice(&original)?;
    fs::remove_file(&parent)?;
    assert!(storage.graph().unwrap_err().to_string().contains("missing"));
    value["dependencies"] =
        serde_json::json!([{"id":{"app":"orders","name":"first"},"checksum":"edited"}]);
    fs::write(&parent, serde_json::to_vec(&value)?)?;
    assert!(storage.graph().unwrap_err().to_string().contains("cycle"));
    fs::write(&parent, [&original[..], b" "].concat())?;
    assert!(storage.graph().unwrap_err().to_string().contains("changed"));
    fs::write(&parent, original)?;
    // The parent happens to sort first. Its FK edge is still compulsory.
    let mut value: serde_json::Value = serde_json::from_slice(&original_child)?;
    value["dependencies"] = serde_json::json!([]);
    fs::write(&child, serde_json::to_vec(&value)?)?;
    assert!(
        storage
            .graph()
            .unwrap_err()
            .to_string()
            .contains("needs dependency")
    );
    fs::write(&child, original_child)?;
    storage.check_history()
}

#[test]
fn joins_independent_heads_and_rejects_overlapping_branches() -> Result<()> {
    let left = tempdir()?;
    let right = tempdir()?;
    let tags = Migrations::new(left.path()).model::<Tag>();
    tags.make_app(&AppMigration::new("catalog", "left"))?;
    let label = Migrations::new(right.path())
        .model::<Label>()
        .make_app(&AppMigration::new("catalog", "right"))?
        .unwrap();
    let second = left.path().join("apps/catalog/right.json");
    let joined = tags.model::<Label>();
    let review = joined.review_app_merge(right.path())?;
    assert_eq!(review.joins["catalog"], ["left", "right"]);
    assert!(!second.exists());
    let right_bytes = fs::read(&label)?;
    fs::write(&label, [&right_bytes[..], b" "].concat())?;
    assert!(
        joined
            .merge_apps_reviewed(right.path(), &review.fingerprint)
            .is_err()
    );
    assert!(!second.exists());
    fs::write(&label, &right_bytes)?;
    let written = joined.merge_apps_reviewed(right.path(), &review.fingerprint)?;
    assert_eq!(written, [second.clone()]);
    assert_eq!(fs::read(second)?, right_bytes);
    assert_eq!(joined.graph()?.heads["catalog"], ["left", "right"]);
    assert!(joined.check_history().is_err());
    let spec = AppMigration::new("catalog", "merge").join();
    let preview = joined.preview_app(&spec)?.unwrap();
    assert!(preview.changes.is_empty() && preview.reversible);
    assert_eq!(preview.dependencies.len(), 2);
    joined.make_app(&spec)?;
    joined.check_history()?;
    assert_eq!(joined.graph()?.heads["catalog"], ["merge"]);

    let conflict = tempdir()?;
    let overlap = Migrations::new(conflict.path())
        .model::<Extended>()
        .make_app(&AppMigration::new("catalog", "other"))?
        .unwrap();
    assert!(joined.review_app_merge(conflict.path()).is_err());
    assert!(!left.path().join("apps/catalog/other.json").exists());
    fs::copy(overlap, left.path().join("apps/catalog/other.json"))?;
    assert!(
        joined
            .make_app(&AppMigration::new("catalog", "collision").join())
            .is_err()
    );
    Ok(())
}

#[test]
fn pinned_prefix_rejects_replacement_and_impossible_installation_orders() -> Result<()> {
    let dir = tempdir()?;
    legacy(dir.path())?;
    let file = dir.path().join("000001.json");
    let original = fs::read(&file)?;
    let storage = Migrations::new(dir.path())
        .model::<Tag>()
        .model::<Line>()
        .model::<Alert>();
    storage.make_app(&AppMigration::new("orders", "line"))?;
    storage.make_app(&AppMigration::new("alerts", "alert").depends_on("orders", "line"))?;
    let graph = storage.graph()?;
    assert_eq!(graph.prefix.unwrap().id, 1);
    assert_eq!(fs::read(&file)?, original);
    assert!(storage.through(1).is_ok());
    assert!(storage.preview_squash(2).is_err());
    assert!(storage.clone().model::<Label>().make().is_err());
    let a = graph.nodes[0].checksum.clone();
    let b = graph.nodes[1].checksum.clone();
    for rows in [
        vec![(2, b)],
        vec![(3, a.clone())],
        vec![(2, a.clone()), (3, a)],
        vec![(2, "unknown".into())],
    ] {
        assert!(storage.ready()?.bind_apps(rows).is_err());
    }
    fs::write(&file, [original.as_slice(), b" "].concat())?;
    assert!(
        storage
            .check_history()
            .unwrap_err()
            .to_string()
            .contains("prefix")
    );
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn installed_order_survives_new_earlier_app_and_a_renamed_column() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};
    let dir = tempdir()?;
    legacy(dir.path())?;
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    let initial = Migrations::new(dir.path()).model::<Tag>();
    initial.apply(&mut db).await?;
    sqlx::query("INSERT INTO catalog_tag(name) VALUES ('original')")
        .execute(&mut db)
        .await?;
    let order = initial.model::<Line>();
    order.make_app(&AppMigration::new("orders", "line"))?;
    order.apply(&mut db).await?;
    sqlx::query("INSERT INTO graph_line(tag_id,amount) VALUES (1,42)")
        .execute(&mut db)
        .await?;
    let applied = order.status(&mut db).await?;
    let next = Migrations::new(dir.path())
        .model::<Tag>()
        .model::<Renamed>()
        .model::<Alert>();
    next.make_app(&AppMigration::new("alerts", "first"))?;
    next.make_app(
        &AppMigration::new("orders", "units")
            .upgrade(Upgrade::rename::<Renamed>("amount", "units")),
    )?;
    assert_eq!(next.graph()?.nodes[0].id.app, "alerts");
    assert!(
        next.status(&mut db)
            .await?
            .entries
            .starts_with(&applied.entries)
    );
    assert_eq!(next.apply(&mut db).await?, 2);
    assert_eq!(next.apply(&mut db).await?, 0);
    assert_eq!(
        sqlx::query_as::<_, (String, i64)>(
            "SELECT t.name,l.units FROM graph_line l JOIN catalog_tag t ON t.id=l.tag_id"
        )
        .fetch_one(&mut db)
        .await?,
        ("original".into(), 42)
    );
    let mut fresh = SqliteConnection::connect("sqlite::memory:").await?;
    assert_eq!(next.apply(&mut fresh).await?, 4);
    next.check(&mut fresh).await?;
    assert_ne!(next.status(&mut db).await?, next.status(&mut fresh).await?);
    db.close().await?;
    fresh.close().await?;
    Ok(())
}

mod installation;
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(in crate::data::migration) use installation::{exercise, exercise_squashed};

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn app_events_keep_a_compact_prefix_and_pin_each_inverse_to_its_own_installation()
-> Result<()> {
    use sqlx::{Connection, SqliteConnection};

    #[derive(Model)]
    #[model(name = "catalog.Tag", table = "catalog_tag", index(slug))]
    struct Searchable {
        id: Key<Self>,
        #[column(max_len = 60, unique)]
        name: String,
        slug: Option<String>,
        note: Option<String>,
    }

    let dir = tempdir()?;
    legacy(dir.path())?;
    let prefix = Migrations::new(dir.path()).model::<Extended>();
    prefix.make()?;
    prefix.squash(2)?;
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    assert_eq!(prefix.squashed().apply(&mut db).await?, 1);
    let indexed = Migrations::new(dir.path()).model::<Searchable>();
    indexed.make_app(&AppMigration::new("catalog", "search"))?;
    let undo = indexed.named_target("catalog", "search", true)?;
    let mut empty = SqliteConnection::connect("sqlite::memory:").await?;
    assert_eq!(undo.apply(&mut empty).await?, 0);
    empty.close().await?;
    sqlx::query("INSERT INTO catalog_tag(name,slug) VALUES ('source','slug')")
        .execute(&mut db)
        .await?;
    assert_eq!(indexed.apply(&mut db).await?, 1);
    assert_eq!(undo.apply(&mut db).await?, 1);
    assert_eq!(indexed.apply(&mut db).await?, 1);
    indexed.check(&mut db).await?;
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id,checksum FROM nuages_migrations ORDER BY id")
            .fetch_all(&mut db)
            .await?;
    assert_eq!(
        rows.iter().map(|row| row.0).collect::<Vec<_>>(),
        [2, 3, 4, 5]
    );
    assert_eq!(rows[1].1, rows[3].1);
    let mut stale = rows.clone();
    stale.push((6, rows[2].1.clone()));
    assert!(indexed.ready()?.bind_apps(stale).is_err());
    assert_eq!(undo.apply(&mut db).await?, 1);
    let latest: String = sqlx::query_scalar("SELECT checksum FROM nuages_migrations WHERE id=6")
        .fetch_one(&mut db)
        .await?;
    assert_ne!(rows[2].1, latest);
    let name: String = sqlx::query_scalar("SELECT name FROM catalog_tag WHERE slug='slug'")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(name, "source");
    db.close().await?;
    Ok(())
}

#[test]
fn squash_covers_only_prerequisites_and_validates_each_original_file() -> Result<()> {
    let dir = tempdir()?;
    let files = Migrations::new(dir.path())
        .model::<Tag>()
        .model::<Line>()
        .model::<Alert>()
        .data_migration(
            DataMigration::new("orders.copy", 1, &["orders.Line"], |_| {
                Box::pin(async { Ok(()) })
            })
            .skip_on_empty(),
        )
        .data_migration(DataMigration::new(
            "orders.seed",
            1,
            &["orders.Line"],
            |_| Box::pin(async { Ok(()) }),
        ));
    for spec in [
        AppMigration::new("catalog", "initial"),
        AppMigration::new("orders", "line"),
        AppMigration::new("alerts", "notice"),
        AppMigration::new("orders", "copy").data("orders.copy", 1),
        AppMigration::new("orders", "seed").data("orders.seed", 1),
    ] {
        files.make_app(&spec)?.unwrap();
    }
    assert!(files.squash("orders.seed".parse::<MigrationId>()?).is_err());
    let end = "orders.copy".parse::<MigrationId>()?;
    let preview = files.preview_squash(end.clone())?;
    let mut value: serde_json::Value = serde_json::from_str(&preview)?;
    assert_eq!(value["format"], 2);
    assert_eq!(value["through"], 3);
    assert_eq!(
        value["apps"],
        serde_json::json!([
            {"app":"catalog","name":"initial"}, {"app":"orders","name":"line"}, {"app":"orders","name":"copy"}
        ])
    );
    assert_eq!(value["skipped_on_empty"][0]["name"], "orders.copy");
    assert!(!preview.contains("graph_alert"));
    let manifest = files.squash(end)?;
    assert_eq!(fs::read_to_string(&manifest)?, preview);
    files.check_history()?;
    value["apps"].as_array_mut().unwrap().swap(0, 1);
    fs::write(&manifest, serde_json::to_vec_pretty(&value)?)?;
    let message = files.check_history().unwrap_err().to_string();
    assert!(message.contains("dependency order"), "{message}");
    fs::write(manifest, preview)?;
    // Amend an otherwise valid leaf. No dependent file pins its checksum.
    let leaf = dir.path().join("apps/orders/copy.json");
    fs::remove_file(dir.path().join("apps/orders/seed.json"))?;
    files.check_history()?;
    let mut changed = fs::read(&leaf)?;
    changed.push(b' ');
    fs::write(leaf, changed)?;
    let message = files.check_history().unwrap_err().to_string();
    assert!(message.contains("invalid squash"), "{message}");
    Ok(())
}

#[test]
fn branch_coverage_uses_identities_and_merge_retains_deployed_manifests() -> Result<()> {
    let root = tempdir()?;
    let path = root.path().join("main");
    fs::create_dir(&path)?;
    legacy(&path)?;
    let files = Migrations::new(&path)
        .model::<Tag>()
        .model::<Line>()
        .model::<Alert>();
    files.make_app(&AppMigration::new("orders", "line"))?;
    files.make_app(&AppMigration::new("alerts", "notice"))?;
    let order = "orders.line".parse::<MigrationId>()?;
    let alert = "alerts.notice".parse::<MigrationId>()?;
    let first = files.squash(order.clone())?;
    let original = fs::read(&first)?;
    let compact = root.path().join("orders");
    let sparse = root.path().join("alerts");
    assert_eq!(files.branch_at(&compact, order)?, 2);
    assert_eq!(files.branch_at(&sparse, alert.clone())?, 2);
    assert!(!sparse.join("squash").exists());
    assert!(!sparse.join("apps/orders").exists());
    assert_eq!(fs::read(compact.join("squash/000002.json"))?, original);
    let alerts = Migrations::new(&sparse).model::<Tag>().model::<Alert>();
    alerts.check_history()?;
    let conflicting = alerts.squash(alert)?;
    let joined = alerts.model::<Line>();
    let message = joined.review_app_merge(&compact).unwrap_err().to_string();
    assert!(message.contains("conflicting squash"), "{message}");
    assert!(!sparse.join("apps/orders").exists());
    fs::remove_file(conflicting)?;
    let review = joined.review_app_merge(&compact)?;
    assert_eq!(review.squashes[0].id, 2);
    assert!(review.joins.is_empty());
    // Simulate a previous attempt getting through just the app file.
    fs::create_dir(sparse.join("apps/orders"))?;
    fs::copy(
        compact.join("apps/orders/line.json"),
        sparse.join("apps/orders/line.json"),
    )?;
    assert!(
        joined
            .merge_apps_reviewed(&compact, &review.fingerprint)
            .is_err()
    );
    let rest = joined.review_app_merge(&compact)?;
    assert!(rest.incoming.is_empty());
    assert_eq!(rest.squashes.len(), 1);
    joined.merge_apps_reviewed(&compact, &rest.fingerprint)?;
    joined.check_history()?;
    assert_eq!(fs::read(sparse.join("squash/000002.json"))?, original);
    let full = root.path().join("copy");
    assert_eq!(joined.branch_to(&full, None)?, 3);
    Migrations::new(full)
        .model::<Tag>()
        .model::<Line>()
        .model::<Alert>()
        .check_history()?;
    let blank = root.path().join("empty");
    assert!(
        Migrations::new(&blank)
            .model::<Line>()
            .model::<Tag>()
            .review_app_merge(&compact)
            .is_err()
    );
    assert!(!blank.exists());
    Ok(())
}
