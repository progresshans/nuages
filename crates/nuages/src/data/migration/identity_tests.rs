//! One stored hierarchy survives changes to its logical and physical names.
use super::{MigrationChange, Migrations, Upgrade};
use crate::{
    Error, Result,
    data::{Key, Model, Ref},
    db::{self, Dialect, Pool},
};
use std::{fs, path::Path};

#[derive(Model)]
#[model(name = "stock.Owner", table = "id_owner")]
struct Owner {
    id: Key<Self>,
}

macro_rules! catalog {
    ($model:ident, $sale:ident, $label:literal, $table:literal, $length:literal) => {
        #[derive(Model)]
        #[model(name=$label, table=$table, scope=owner, unique(owner, parent, slot), index(sold), check(sold <= capacity))]
        struct $model {
            id: Key<Self>,
            #[column(on_delete = Restrict)]
            owner: Ref<Owner>,
            #[column(unique, max_len = 16)]
            sku: String,
            #[column(max_len = $length)]
            title: String,
            #[column(on_delete = Restrict)]
            parent: Option<Ref<Self>>,
            slot: i64,
            capacity: i64,
            #[column(min = 0)]
            sold: i64,
        }

        #[derive(Model)]
        #[model(name = "stock.Sale", table = "id_sale", scope=owner)]
        struct $sale {
            id: Key<Self>,
            #[column(on_delete = Restrict)]
            owner: Ref<Owner>,
            #[column(on_delete = Restrict)]
            product: Ref<$model>,
        }
    };
}

catalog!(Old, OldSale, "stock.Item", "id_item", 20);
catalog!(Labeled, LabeledSale, "stock.Product", "id_item", 20);
catalog!(Moved, MovedSale, "stock.Product", "id_product", 20);
catalog!(Entry, Sale, "stock.Entry", "id_entry", 20);
catalog!(Changed, ChangedSale, "stock.Entry", "id_entry", 40);

fn history<M: Model, S: Model>(path: &Path) -> Migrations {
    Migrations::new(path)
        .module("media", include_str!("../../media/schema.sql"))
        .module("attachments", include_str!("../../attachments/schema.sql"))
        .model::<Owner>()
        .model::<M>()
        .model::<S>()
}

#[test]
fn identity_requires_an_exact_mapping_and_unchanged_definitions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path();
    history::<Old, OldSale>(path).make()?;
    let current = history::<Entry, Sale>(path);
    assert!(current.preview().is_err());
    assert!(
        !history::<Changed, ChangedSale>(path)
            .review_draft()?
            .decisions
            .iter()
            .any(|decision| matches!(decision, super::MigrationDecision::RenameModel { .. }))
    );
    assert!(
        current
            .preview_with(&[Upgrade::rename_model::<Entry>("stock.Unknown")])
            .is_err()
    );
    assert!(
        history::<Changed, ChangedSale>(path)
            .preview_with(&[Upgrade::rename_model::<Changed>(Old::NAME)])
            .is_err()
    );
    assert!(
        history::<Changed, ChangedSale>(path)
            .preview_with(&[
                Upgrade::rename_model::<Changed>(Old::NAME),
                Upgrade::widen::<Changed>("title")
            ])
            .is_err()
    );
    assert!(
        current
            .model::<Old>()
            .preview_with(&[Upgrade::rename_model::<Entry>(Old::NAME)])
            .is_err()
    );
    Ok(())
}

fn record<From: Model, To: Model>(current: &Migrations) -> Result<()> {
    let draft = current.review_draft()?;
    assert!(draft.blocker.is_some() && draft.automatic.is_empty());
    assert_eq!(
        draft.decisions,
        [super::MigrationDecision::RenameModel {
            from: From::NAME.into(),
            to: To::NAME.into(),
            from_table: From::TABLE.into(),
            to_table: To::TABLE.into(),
        }]
    );
    let edit = [Upgrade::rename_model::<To>(From::NAME)];
    let preview = current.preview_with(&edit)?.unwrap();
    assert_eq!(preview.version, 6);
    assert_eq!(
        preview.changes,
        [MigrationChange::RenameModel {
            from: From::NAME.into(),
            to: To::NAME.into(),
            from_table: From::TABLE.into(),
            to_table: To::TABLE.into(),
        }]
    );
    current.make_with(&edit)?.unwrap();
    assert!(current.make()?.is_none());
    Ok(())
}

#[test]
fn grant_renames_require_a_single_record_and_continuous_names() -> Result<()> {
    let root = tempfile::tempdir()?;
    let original = root.path().join("original");
    let path = original.as_path();
    history::<Old, OldSale>(path).make()?;
    record::<Old, Labeled>(&history::<Labeled, LabeledSale>(path))?;
    let moved = history::<Moved, MovedSale>(path);
    record::<Labeled, Moved>(&moved)?;
    // A later physical table move did not rename the permission namespace.
    let h = moved.ready()?;
    assert_eq!(h.grant_rename(Old::NAME, Moved::NAME)?.0, 2);
    assert!(h.grant_rename(Moved::NAME, Labeled::NAME).is_err());
    assert!(h.grant_rename(Moved::NAME, Old::NAME).is_err());
    let current = history::<Entry, Sale>(path);
    record::<Moved, Entry>(&current)?;
    let h = current.ready()?;
    assert!(h.grant_rename(Old::NAME, Entry::NAME).is_err());
    assert!(h.grant_rename(Old::NAME, Moved::NAME).is_err());
    assert_eq!(h.grant_rename(Moved::NAME, Entry::NAME)?.0, 4);
    // Reusing the source for a new table or recycling an earlier destination
    // cannot authorize moving grants belonging to either incarnation.
    let branch = root.path().join("reuse");
    current.branch_to(&branch, None)?;
    let reused = history::<Entry, Sale>(&branch).model::<Moved>();
    reused.make()?;
    assert!(
        reused
            .ready()?
            .grant_rename(Moved::NAME, Entry::NAME)
            .is_err()
    );
    let recycled = history::<Old, OldSale>(path);
    record::<Entry, Old>(&recycled)?;
    assert!(
        recycled
            .ready()?
            .grant_rename(Entry::NAME, Old::NAME)
            .is_err()
    );
    Ok(())
}

async fn interrupt(pool: &Pool, current: &Migrations) -> Result<()> {
    #[cfg(feature = "sqlite")]
    if pool.dialect() == Dialect::Sqlite {
        // Native RENAME also retargets this external view. It then prevents the
        // table rewrite that refreshes generated CHECK and UNIQUE names.
        db::query("CREATE VIEW catalog_report AS SELECT id,title FROM id_item")
            .execute(pool)
            .await?;
        pool.migrate(current, "plan").await?;
        assert!(pool.migrate(current, "apply").await.is_err());
        let title: String = db::query_scalar("SELECT title FROM catalog_report WHERE id=2")
            .fetch_one(pool)
            .await?;
        assert_eq!(title, "파랑");
        db::query("DROP VIEW catalog_report").execute(pool).await?;
    }
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != Dialect::Sqlite {
        super::server::tests::interrupt_identity(pool, current, false).await?;
    }
    let status = pool.migrate(current, "status").await?;
    if pool.dialect() == Dialect::MySql {
        assert!(status.contains("observed=1/"), "{status}");
    } else {
        assert!(status.contains("pending"), "{status}");
        let title: String = db::query_scalar("SELECT title FROM id_item WHERE id=2")
            .fetch_one(pool)
            .await?;
        assert_eq!(title, "파랑");
    }
    Ok(())
}

async fn file_owner(pool: &Pool) -> Result<String> {
    let name: String=db::query_scalar(
        "SELECT c.owner_table FROM nuages_cover c JOIN nuages_attachment a ON a.owner_table=c.owner_table
         WHERE c.object_id=2 AND c.file_id='media-1' AND a.owner_key='2' AND a.status='linked' AND a.id='file-1'"
    ).fetch_one(pool).await?;
    Ok(name)
}

pub(super) async fn exercise(pool: &Pool, path: &Path) -> Result<()> {
    let old = history::<Old, OldSale>(path);
    let first = old.make()?.unwrap();
    let bytes = fs::read(&first)?;
    pool.migrate(&old, "apply").await?;
    for _ in 0..2 {
        db::query(match pool.dialect() {
            Dialect::MySql => "INSERT INTO id_owner () VALUES ()",
            _ => "INSERT INTO id_owner DEFAULT VALUES",
        })
        .execute(pool)
        .await?;
    }
    db::query(
        "INSERT INTO id_item(owner_id,sku,title,slot,capacity,sold)
               VALUES (1,'root','Pen',1,20,5)",
    )
    .execute(pool)
    .await?;
    db::query(
        "INSERT INTO id_item(owner_id,sku,title,parent_id,slot,capacity,sold)
               VALUES (1,'blue','파랑',1,2,8,3), (1,'retired','Red',1,3,2,0)",
    )
    .execute(pool)
    .await?;
    db::query("INSERT INTO id_sale(owner_id,product_id) VALUES (1,2)")
        .execute(pool)
        .await?;
    db::query("DELETE FROM id_item WHERE id=3")
        .execute(pool)
        .await?;

    db::query("INSERT INTO nuages_media(id,status,expires_at) VALUES ('media-1','linked',0)")
        .execute(pool)
        .await?;
    db::query(
        "INSERT INTO nuages_cover(owner_table,object_id,file_id) VALUES ('id_item',2,'media-1')",
    )
    .execute(pool)
    .await?;
    db::query("INSERT INTO nuages_attachment_store(id,backend) VALUES (1,'local')")
        .execute(pool)
        .await?;
    db::query("INSERT INTO nuages_attachment(id,batch_id,owner_table,owner_key,slot,position_in_slot,
               file_name,backend,storage_key,size,digest,status,expires_at)
               VALUES ('file-1','batch','id_item','2','manual',0,'notes.txt','local',?,1,?,'linked',0)")
        .bind(vec![1u8;32]).bind(vec![2u8;32]).execute(pool).await?;
    let labeled = history::<Labeled, LabeledSale>(path);
    record::<Old, Labeled>(&labeled)?;
    pool.migrate(&labeled, "apply").await?;
    let moved = history::<Moved, MovedSale>(path);
    record::<Labeled, Moved>(&moved)?;
    pool.migrate(&moved, "plan").await?;
    interrupt(pool, &moved).await?;
    // Before completion, an interrupted operation must not expose the
    // existing owner's files under another table.
    assert_eq!(file_owner(pool).await?, "id_item");
    pool.migrate(&moved, "apply").await?;
    let kept: i64 = db::query_scalar("SELECT sold FROM id_product WHERE sku='blue'")
        .fetch_one(pool)
        .await?;
    assert_eq!(kept, 3);
    assert_eq!(file_owner(pool).await?, "id_product");
    let final_state = history::<Entry, Sale>(path);
    record::<Moved, Entry>(&final_state)?;
    #[cfg(feature = "mysql")]
    if pool.dialect() == Dialect::MySql {
        super::server::tests::interrupt_identity(pool, &final_state, true).await?;
        let status = pool.migrate(&final_state, "status").await?;
        assert!(status.contains("observed=2/2"), "{status}");
        // Simulate a counter reset between the DDL and its journal update.
        // Row 3 was deleted, so MAX(id)+1 is not a safe restart position.
        db::query("ALTER TABLE id_entry AUTO_INCREMENT=3")
            .execute(pool)
            .await?;
        assert!(pool.migrate(&final_state, "apply").await.is_err());
        db::query("ALTER TABLE id_entry AUTO_INCREMENT=4")
            .execute(pool)
            .await?;
    }
    pool.migrate(&final_state, "apply").await?;
    pool.migrate(&final_state, "apply").await?;
    pool.migrate(&final_state, "check").await?;
    assert_eq!(fs::read(first)?, bytes);

    let row: (i64, String, i64, String) = db::query_as(
        "SELECT c.id,c.title,p.id,p.sku FROM id_sale s
         JOIN id_entry c ON s.product_id=c.id JOIN id_entry p ON c.parent_id=p.id",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(row, (2, "파랑".into(), 1, "root".into()));
    // Probe the next allocation before duplicate checks. A deleted id must
    // stay retired, even on engines where failed inserts consume identities.
    db::query(
        "INSERT INTO id_entry(owner_id,sku,title,parent_id,slot,capacity,sold)
               VALUES (1,'new','Green',1,3,10,0)",
    )
    .execute(pool)
    .await?;
    let next: i64 = db::query_scalar("SELECT id FROM id_entry WHERE sku='new'")
        .fetch_one(pool)
        .await?;
    assert!(next > 3);
    for sql in [
        "UPDATE id_entry SET sold=9 WHERE id=2",
        "UPDATE id_entry SET title='123456789012345678901' WHERE id=2",
        "UPDATE id_entry SET parent_id=999 WHERE id=2",
        "UPDATE id_sale SET product_id=999",
        "UPDATE id_sale SET owner_id=2",
        "DELETE FROM id_entry WHERE id=2",
    ] {
        assert!(
            matches!(
                db::query(sql).execute(pool).await.map_err(Error::from),
                Err(Error::Constraint)
            ),
            "{sql}"
        );
    }
    for sql in [
        "UPDATE id_entry SET sku='root' WHERE id=2",
        "UPDATE id_entry SET slot=3 WHERE id=2",
    ] {
        assert!(
            matches!(
                db::query(sql).execute(pool).await.map_err(Error::from),
                Err(Error::Duplicate)
            ),
            "{sql}"
        );
    }
    assert_eq!(file_owner(pool).await?, "id_entry");
    let schema = final_state.schema()?;
    super::composite::verify_index(pool, &schema.models[Entry::NAME], &["sold"]).await?;
    // Reuse the released label and physical table for independent data.
    // Existing FKs must keep targeting the moved rows, not this empty table.
    let reused = final_state.model::<Old>();
    reused.make()?.unwrap();
    pool.migrate(&reused, "apply").await?;
    pool.migrate(&reused, "check").await?;
    let n: i64 = db::query_scalar("SELECT COUNT(*) FROM id_item")
        .fetch_one(pool)
        .await?;
    assert_eq!(n, 0);
    assert!(matches!(
        db::query("DELETE FROM id_entry WHERE id=2")
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn identity_moves_keep_rows_recover_and_replay_from_the_original_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let files = root.path().join("migrations");
    for replay in [false, true] {
        let dir = tempfile::tempdir()?;
        fs::create_dir(dir.path().join(".local"))?;
        let pool = db::Database::sqlite()
            .connect(dir.path(), 1, db::Open::Apply)
            .await?;
        if replay {
            let current = history::<Entry, Sale>(&files).model::<Old>();
            pool.migrate(&current, "apply").await?;
            pool.migrate(&current, "check").await?;
            let count: i64 = db::query_scalar("SELECT COUNT(*) FROM id_entry")
                .fetch_one(&pool)
                .await?;
            assert_eq!(count, 0);
        } else {
            exercise(&pool, &files).await?;
        }
        pool.close().await;
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn grant_rename_uses_the_installed_app_position_and_tip() -> Result<()> {
    use super::AppMigration;

    #[derive(Model)]
    #[model(name = "alerts.Notice", table = "id_alert")]
    struct Alert {
        id: Key<Self>,
    }

    let dir = tempfile::tempdir()?;
    fs::create_dir(dir.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(dir.path(), 1, db::Open::Apply)
        .await?;
    let path = dir.path().join("migrations");
    history::<Old, OldSale>(&path).make()?;
    let renamed = history::<Labeled, LabeledSale>(&path);
    renamed.make_app(
        &AppMigration::new("stock", "rename").upgrade(Upgrade::rename_model::<Labeled>(Old::NAME)),
    )?;
    pool.migrate(&renamed, "apply").await?;

    let current = renamed.model::<Alert>();
    current.make_app(&AppMigration::new("alerts", "initial"))?;
    assert_eq!(
        current.ready()?.grant_rename(Old::NAME, Labeled::NAME)?.0,
        3
    );
    let mut pending = pool.begin().await?;
    assert!(
        current
            .grant_rename_record(&mut pending, Old::NAME, Labeled::NAME, false)
            .await
            .is_err()
    );
    pending.rollback().await?;
    pool.migrate(&current, "apply").await?;
    pool.migrate(&current, "check").await?;
    for apply in [false, true] {
        let mut tx = if apply {
            pool.begin_write().await?
        } else {
            pool.begin().await?
        };
        let position = current
            .grant_rename_record(&mut tx, Old::NAME, Labeled::NAME, apply)
            .await?;
        assert_eq!(position, 2);
        tx.rollback().await?;
    }
    pool.close().await;
    Ok(())
}
