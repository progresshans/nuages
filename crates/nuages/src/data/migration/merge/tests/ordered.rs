use super::*;
use crate::db::{self, Pool};

macro_rules! record {
    ($ty:ident, [$($rule:meta),*] $(, $column:ident:$kind:ty)*) => {
        #[derive(Model)]
        #[model(name = "inventory.Lot", table = "inventory_lot" $(,$rule)*)]
        struct $ty {
            id: Key<Self>,
            units: i64,
            $($column:$kind,)*
        }
    };
}
record!(Base, []);
record!(Local, [], note: Option<String>);
record!(Incoming, [], serial: Option<i64>);
record!(Unique, [unique(serial)], serial: Option<i64>);
record!(Guarded, [unique(serial),check(units >= 0)], serial: Option<i64>);
record!(Both, [unique(serial),check(units >= 0)], serial: Option<i64>, note: Option<String>);
record!(Conflict, [unique(serial),check(units >= 0)], serial: Option<i64>, note: Option<i64>);

fn schema<M: Model>(path: &Path) -> Migrations {
    Migrations::new(path).model::<M>()
}

#[test]
fn branch_boundaries_and_late_conflicts_never_overwrite_a_file() -> Result<()> {
    let root = tempdir()?;
    let path = root.path().join("local");
    let incoming = root.path().join("other");
    schema::<Base>(&path).make()?;
    let local = schema::<Local>(&path);
    local.make()?;
    let compact = local.squash(2)?;
    assert!(local.branch_to(&incoming, Some(3)).is_err());
    assert!(!incoming.exists());
    assert!(local.branch_to(path.join("nested"), None).is_err());
    assert_eq!(local.branch_to(&incoming, Some(1))?, 1);
    assert!(!incoming.join("squash").exists());
    assert!(local.branch_to(&incoming, None).is_err());
    let copy = root.path().join("full");
    assert_eq!(local.branch_to(&copy, None)?, 2);
    assert_eq!(
        fs::read(copy.join("squash/000002.json"))?,
        fs::read(compact)?
    );
    schema::<Local>(&copy).check_history()?;
    schema::<Incoming>(&incoming).make()?;
    schema::<Unique>(&incoming).make()?;
    schema::<Guarded>(&incoming).make()?;
    schema::<Conflict>(&incoming).make()?;
    let prev = fs::read(path.join("000002.json"))?;
    let merged = schema::<Both>(&path);
    let conflict = merged.review_merge(&incoming)?;
    assert!(
        conflict
            .conflict
            .as_deref()
            .unwrap()
            .contains("inventory.Lot.note")
    );
    assert!(conflict.fingerprint.is_none() && conflict.append.is_empty());
    assert_eq!(conflict.local.len(), 1);
    assert_eq!(conflict.incoming.len(), 4);
    for error in [
        merged.preview_ordered_merge(&incoming).unwrap_err(),
        merged.merge_ordered_from(&incoming).unwrap_err(),
    ] {
        assert!(error.to_string().contains("inventory.Lot.note"), "{error}");
    }
    assert_eq!(fs::read(path.join("000002.json"))?, prev);
    assert!(!path.join("000003.json").exists());
    Ok(())
}

#[test]
fn approval_binds_both_checked_branches_and_the_exact_append() -> Result<()> {
    let root = tempdir()?;
    let path = root.path().join("local");
    let other = root.path().join("incoming");
    let first = schema::<Base>(&path);
    first.make()?;
    first.branch_to(&other, None)?;
    schema::<Local>(&path).make()?;
    schema::<Incoming>(&other).make()?;
    schema::<Unique>(&other).make()?;
    let incoming = schema::<Guarded>(&other);
    incoming.make()?;
    let combined = schema::<Both>(&path);
    let review = combined.review_merge(&other)?;
    assert_eq!(review.common.id, 1);
    assert_eq!(review.local[0].parent, review.common);
    assert_eq!(review.incoming[0].parent, review.common);
    assert_ne!(review.incoming[0].checksum, review.local[0].checksum);
    assert_eq!(review.append.len(), 3);
    assert_eq!(review.append[0].parent.checksum, review.local[0].checksum);
    assert_eq!(review.append[2].parent.checksum, review.append[1].checksum);
    let fingerprint = review.fingerprint.unwrap();
    let original = files(&path)?;
    let tip = other.join("000004.json");
    let bytes = fs::read(&tip)?;
    // Change only the valid file's whitespace. The resulting model and
    // planned changes are identical but the reviewed predecessor is stale.
    fs::write(&tip, [&bytes[..], b" "].concat())?;
    assert!(combined.merge_reviewed(&other, &fingerprint).is_err());
    assert_eq!(files(&path)?, original);
    fs::write(&tip, bytes)?;
    let written = combined.merge_reviewed(&other, &fingerprint)?;
    assert_eq!(written.len(), 3);
    let final_files = files(&path)?;
    assert!(combined.merge_reviewed(&other, &fingerprint).is_err());
    assert_eq!(files(&path)?, final_files);
    // Recover after a partial copy by reviewing just the remaining work.
    let partial = root.path().join("partial");
    combined.branch_to(&partial, Some(3))?;
    let partial = schema::<Both>(&partial);
    assert!(partial.merge_reviewed(&other, &fingerprint).is_err());
    let rest = partial.review_merge(&other)?;
    assert_eq!(rest.append.len(), 2);
    partial.merge_reviewed(&other, &rest.fingerprint.unwrap())?;
    assert_eq!(files(&partial.path)?, final_files);
    let current = combined.review_merge(&other)?;
    assert!(current.append.is_empty());
    assert!(
        combined
            .merge_reviewed(&other, &current.fingerprint.unwrap())?
            .is_empty()
    );
    Ok(())
}

pub(in crate::data::migration) async fn exercise(pool: &Pool, root: &Path) -> Result<()> {
    let path = root.join("local");
    let incoming = root.join("other");
    let first = schema::<Base>(&path);
    first.make()?;
    let installed = schema::<Local>(&path);
    installed.make()?;
    pool.migrate(&installed, "apply").await?;
    db::query("INSERT INTO inventory_lot(units,note) VALUES (8,'before'),(2,'second')")
        .execute(pool)
        .await?;
    let original = files(&path)?;
    first.branch_to(&incoming, Some(1))?;
    schema::<Incoming>(&incoming).make()?;
    schema::<Unique>(&incoming).make()?;
    schema::<Guarded>(&incoming).make()?;
    let remote = files(&incoming)?;
    let combined = schema::<Both>(&path);
    let plan = combined.preview_ordered_merge(&incoming)?;
    assert!(
        plan.contains("inventory.Lot.serial") && plan.contains("UNIQUE") && plan.contains("CHECK")
    );
    assert_eq!(files(&path)?, original);
    let written = combined.merge_ordered_from(&incoming)?;
    assert_eq!(written.len(), 3);
    assert!(combined.merge_ordered_from(&incoming)?.is_empty());
    // Re-run after just the first rebased file made it into a checkout.
    let partial = root.join("partial");
    combined.branch_to(&partial, Some(3))?;
    assert_eq!(
        schema::<Both>(&partial)
            .merge_ordered_from(&incoming)?
            .len(),
        2
    );
    assert_eq!(files(&partial)?, files(&path)?);
    assert_eq!(files(&incoming)?, remote);
    for (name, bytes) in original {
        assert_eq!(fs::read(path.join(name))?, bytes);
    }
    pool.migrate(&combined, "apply").await?;
    db::query("UPDATE inventory_lot SET serial=71 WHERE id=1")
        .execute(pool)
        .await?;
    for statement in [
        "UPDATE inventory_lot SET serial=71 WHERE id=2",
        "UPDATE inventory_lot SET units=-1 WHERE id=1",
    ] {
        assert!(db::query(statement).execute(pool).await.is_err());
    }
    let row: (i64, String, i64) =
        db::query_as("SELECT units,note,serial FROM inventory_lot WHERE id=1")
            .fetch_one(pool)
            .await?;
    assert_eq!(row, (8, "before".into(), 71));
    db::query("INSERT INTO inventory_lot(units,note,serial) VALUES (5,'after',72)")
        .execute(pool)
        .await?;
    let third: i64 = db::query_scalar("SELECT id FROM inventory_lot WHERE serial=72")
        .fetch_one(pool)
        .await?;
    assert_eq!(third, 3);
    pool.migrate(&combined, "check").await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn retain_live_rows_and_replay_separate_ddl_steps() -> Result<()> {
    let root = tempdir()?;
    fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 1, db::Open::Apply)
        .await?;
    exercise(&pool, root.path()).await?;
    pool.close().await;
    Ok(())
}
