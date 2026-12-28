//! Move uniqueness from a booking reference to the new claim code and
//! independently enforce a serial number on UUID passes in the same file.
use super::{Migrations, copy, verify_index};
use crate::{
    Error, Result,
    data::{Key, Model, Ref, UuidKey},
    db::{self, Pool},
};

// Long enough that PostgreSQL has to truncate its generated constraint name.
#[derive(Model)]
#[model(
    name = "claims.Batch",
    table = "single_reservation_batch",
    index(ordinal)
)]
struct Original {
    id: Key<Self>,
    #[column(max_len = 48, unique)]
    legacy_reference_for_original_reservation_invoice: String,
    ordinal: i64,
}

#[derive(Model)]
#[model(
    name = "claims.Batch",
    table = "single_reservation_batch",
    index(ordinal)
)]
struct Batch {
    id: Key<Self>,
    #[column(max_len = 48, unique)]
    legacy_reference_for_original_reservation_invoice: String,
    ordinal: i64,
    #[column(max_len = 48)]
    claim: Option<String>,
}

#[derive(Model)]
#[model(
    name = "claims.Batch",
    table = "single_reservation_batch",
    unique(ordinal)
)]
struct Claimed {
    id: Key<Self>,
    #[column(max_len = 48)]
    legacy_reference_for_original_reservation_invoice: String,
    ordinal: i64,
    #[column(max_len = 48, unique)]
    claim: Option<String>,
}

#[derive(Model)]
#[model(name = "claims.Pass", table = "single_pass", index(batch))]
struct Pass {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    batch: Ref<Batch>,
    #[column(min = 1)]
    serial_no: i64,
}

#[derive(Model)]
#[model(name = "claims.Pass", table = "single_pass", index(batch))]
struct Numbered {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    batch: Ref<Batch>,
    #[column(min = 1, unique)]
    serial_no: i64,
}

const FIRST: &str = "28e0cf2e-dc8e-4f51-bc89-1e441102eeb0";
const LAST: &str = "f552aef5-5220-436c-bfdf-ad5434fbd3ea";

async fn conflict(
    pool: &Pool,
    history: &Migrations,
    command: &str,
    field: &str,
    first: &str,
    last: &str,
) -> Result<()> {
    let Err(Error::Schema(reason)) = pool.migrate(history, command).await else {
        panic!("expected duplicate {field} on {command}")
    };
    assert!(
        reason.contains(field) && reason.contains(first) && reason.contains(last),
        "{reason}"
    );
    assert!(!reason.contains("Secret") && !reason.contains("batch-A"));
    Ok(())
}

async fn preserved(pool: &Pool, parent: i64, high: i64) -> Result<i64> {
    let row: (String, i64, String) = db::query_as(
        "SELECT p.id,p.batch_id,b.claim FROM single_pass p
         JOIN single_reservation_batch b ON p.batch_id=b.id WHERE p.id=?",
    )
    .bind(FIRST)
    .fetch_one(pool)
    .await?;
    assert_eq!(
        (row.0.as_str(), row.1, row.2.as_str()),
        (FIRST, parent, "Secret")
    );
    assert!(matches!(
        db::query("DELETE FROM single_reservation_batch WHERE id=?")
            .bind(parent)
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    verify_index(pool, "single_reservation_batch", "ordinal", true).await?;
    verify_index(pool, "single_pass", "batch_id", true).await?;
    // Several NULL claims must be allowed. Rebuilding either table cannot
    // rewind the historical key allocator to the last surviving id.
    db::query(
        "INSERT INTO single_reservation_batch
        (legacy_reference_for_original_reservation_invoice,ordinal) VALUES ('new',4)",
    )
    .execute(pool)
    .await?;
    let next: i64 = db::query_scalar("SELECT MAX(id) FROM single_reservation_batch")
        .fetch_one(pool)
        .await?;
    assert!(next > high);
    db::query("DELETE FROM single_reservation_batch WHERE id=?")
        .bind(next)
        .execute(pool)
        .await?;
    Ok(next)
}

pub(super) async fn exercise(pool: &Pool, base: &Migrations) -> Result<Migrations> {
    #[cfg(feature = "postgres")]
    let saved;
    #[cfg(feature = "postgres")]
    let base = if pool.dialect() == crate::db::Dialect::Postgres {
        saved = colliding_names(pool, base).await?;
        &saved
    } else {
        base
    };
    let original = copy(base).model::<Original>().model::<Pass>();
    original.make()?;
    pool.migrate(&original, "apply").await?;
    db::query(
        "INSERT INTO single_reservation_batch
        (legacy_reference_for_original_reservation_invoice,ordinal) VALUES
        ('batch-A',1),('batch-B',2),('batch-C',3),('deleted',4)",
    )
    .execute(pool)
    .await?;
    let ids: Vec<i64> =
        db::query_scalar("SELECT id FROM single_reservation_batch ORDER BY ordinal")
            .fetch_all(pool)
            .await?;
    let (first, last) = (ids[0].to_string(), ids[1].to_string());
    db::query("DELETE FROM single_reservation_batch WHERE id=?")
        .bind(ids[3])
        .execute(pool)
        .await?;
    for id in [FIRST, LAST] {
        db::query("INSERT INTO single_pass(id,batch_id,serial_no) VALUES (?,?,17)")
            .bind(id)
            .bind(ids[0])
            .execute(pool)
            .await?;
    }

    // A column added in v2 has its own MySQL marker. A later type change
    // must retain that marker for the preceding catalog to be recoverable.
    let before = copy(base).model::<Batch>().model::<Pass>();
    before.make()?;
    pool.migrate(&before, "apply").await?;
    db::query("UPDATE single_reservation_batch SET claim='Secret' WHERE ordinal IN (1,2)")
        .execute(pool)
        .await?;

    let after = copy(base).model::<Claimed>().model::<Numbered>();
    let path = after.make()?.unwrap();
    let source = std::fs::read(&path)?;
    for command in ["plan", "apply"] {
        conflict(pool, &after, command, "claim", &first, &last).await?;
    }
    db::query("UPDATE single_reservation_batch SET claim='secret' WHERE ordinal=2")
        .execute(pool)
        .await?;
    conflict(pool, &after, "apply", "serial_no", FIRST, LAST).await?;
    db::query("UPDATE single_pass SET serial_no=18 WHERE id=?")
        .bind(LAST)
        .execute(pool)
        .await?;
    pool.migrate(&after, "plan").await?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::super::server::tests::interrupt_keys(pool, &after, false).await?;
    pool.migrate(&after, "apply").await?;
    pool.migrate(&after, "check").await?;
    let high = preserved(pool, ids[0], ids[3]).await?;
    let claim = || db::query("UPDATE single_reservation_batch SET claim='Secret' WHERE ordinal=2");
    let number = || db::query("UPDATE single_pass SET serial_no=17 WHERE id=?").bind(LAST);
    // The named one-column key and the inline keys must remain distinct.
    for write in [
        claim(),
        number(),
        db::query("UPDATE single_reservation_batch SET ordinal=1 WHERE ordinal=2"),
    ] {
        assert!(matches!(
            write.execute(pool).await.map_err(Error::from),
            Err(Error::Duplicate)
        ));
    }

    let previous = || {
        db::query(
            "UPDATE single_reservation_batch
             SET legacy_reference_for_original_reservation_invoice='batch-A' WHERE ordinal=2",
        )
    };
    previous().execute(pool).await?;
    for command in ["plan-reverse", "revert"] {
        conflict(
            pool,
            &after,
            command,
            "legacy_reference_for_original_reservation_invoice",
            &first,
            &last,
        )
        .await?;
    }
    db::query(
        "UPDATE single_reservation_batch
        SET legacy_reference_for_original_reservation_invoice='batch-B' WHERE ordinal=2",
    )
    .execute(pool)
    .await?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::super::server::tests::interrupt_keys(pool, &after, true).await?;
    pool.migrate(&after, "revert").await?;
    let high = preserved(pool, ids[0], high).await?;
    assert!(matches!(
        previous().execute(pool).await.map_err(Error::from),
        Err(Error::Duplicate)
    ));
    claim().execute(pool).await?;
    number().execute(pool).await?;
    conflict(pool, &after, "apply", "claim", &first, &last).await?;
    db::query("UPDATE single_reservation_batch SET claim=NULL WHERE ordinal=2")
        .execute(pool)
        .await?;
    db::query("UPDATE single_pass SET serial_no=18 WHERE id=?")
        .bind(LAST)
        .execute(pool)
        .await?;
    pool.migrate(&after, "apply").await?;
    assert_eq!(std::fs::read(&path)?, source);
    preserved(pool, ids[0], high).await?;

    // Removing the declarations in a new forward migration uses the same
    // constraint discovery and checkpoints as the inverse.
    before.make()?;
    pool.migrate(&before, "apply").await?;
    pool.migrate(&before, "check").await?;
    assert!(matches!(
        previous().execute(pool).await.map_err(Error::from),
        Err(Error::Duplicate)
    ));
    claim().execute(pool).await?;
    number().execute(pool).await?;
    Ok(before)
}

#[test]
fn inline_and_model_level_declarations_have_distinct_histories() -> Result<()> {
    #[derive(Model)]
    #[model(name = "catalog.Tag", table = "catalog_tag")]
    struct Plain {
        id: Key<Self>,
        #[column(max_len = 60)]
        name: String,
    }
    #[derive(Model)]
    #[model(name = "catalog.Tag", table = "catalog_tag", unique(name))]
    struct Named {
        id: Key<Self>,
        #[column(max_len = 60)]
        name: String,
    }
    #[derive(Model)]
    #[model(name = "catalog.Tag", table = "catalog_tag", unique(name))]
    struct Both {
        id: Key<Self>,
        #[column(max_len = 60, unique)]
        name: String,
    }
    let dir = tempfile::tempdir()?;
    super::super::tests::legacy(dir.path())?;
    let path = dir.path().join("000001.json");
    let source = std::fs::read(&path)?;
    let base = Migrations::new(dir.path());
    let named = copy(&base).model::<Named>();
    let plain = copy(&base).model::<Plain>();
    let inline = copy(&base).model::<super::super::tests::Tag>();
    assert!(matches!(named.make(), Err(Error::Schema(_))));
    assert!(matches!(
        copy(&base).model::<Both>().make(),
        Err(Error::Schema(_))
    ));
    assert!(inline.make()?.is_none());
    plain.make()?.unwrap();
    named.make()?.unwrap();
    assert!(matches!(inline.make(), Err(Error::Schema(_))));
    plain.make()?.unwrap();
    inline.make()?.unwrap();
    assert!(inline.make()?.is_none());
    assert_eq!(std::fs::read(path)?, source);
    Ok(())
}

#[test]
fn column_keys_do_not_change_relations_or_infer_other_field_edits() -> Result<()> {
    #[derive(Model)]
    #[model(name = "claims.Pass", table = "single_pass", index(batch))]
    struct Exclusive {
        id: UuidKey<Self>,
        #[column(on_delete = Restrict, unique)]
        batch: Ref<Batch>,
        #[column(min = 1)]
        serial_no: i64,
    }
    #[derive(Model)]
    #[model(name = "claims.Pass", table = "single_pass", index(batch))]
    struct Narrower {
        id: UuidKey<Self>,
        #[column(on_delete = Restrict)]
        batch: Ref<Batch>,
        #[column(min = 2, unique)]
        serial_no: i64,
    }
    let root = tempfile::tempdir()?;
    let base = Migrations::new(root.path()).model::<Batch>();
    let before = copy(&base).model::<Pass>();
    before.make()?.unwrap();
    for changed in [
        copy(&base).model::<Exclusive>(),
        copy(&base).model::<Narrower>(),
    ] {
        assert!(matches!(changed.make(), Err(Error::Schema(_))));
    }
    assert!(before.make()?.is_none());
    Ok(())
}

#[cfg(feature = "postgres")]
pub(in crate::data::migration) async fn colliding_names(
    pool: &Pool,
    base: &Migrations,
) -> Result<Migrations> {
    let named = base.ready()?.graph.is_some();
    let record = |files: &Migrations, name: &str| -> Result<()> {
        if named {
            files
                .make_app(&crate::data::AppMigration::new("payment", name))?
                .unwrap();
        } else {
            files.make()?.unwrap();
        }
        Ok(())
    };
    // PostgreSQL truncates the same prefix, then picks a suffix. The later
    // column got the first name, so column order cannot recreate this state.
    #[derive(Model)]
    #[model(
        name = "payment.Invoices",
        table = "billing_invoice_reservations_long_source"
    )]
    struct Later {
        id: Key<Self>,
        legacy_billing_account_identifier_for_reservation_owner: i64,
        #[column(unique)]
        legacy_billing_account_identifier_for_reservation_sender: i64,
    }
    #[derive(Model)]
    #[model(
        name = "payment.Invoices",
        table = "billing_invoice_reservations_long_source"
    )]
    struct Both {
        id: Key<Self>,
        #[column(unique)]
        legacy_billing_account_identifier_for_reservation_owner: i64,
        #[column(unique)]
        legacy_billing_account_identifier_for_reservation_sender: i64,
    }
    #[derive(Model)]
    #[model(
        name = "payment.Invoices",
        table = "billing_invoice_reservations_long_source"
    )]
    struct Neither {
        id: Key<Self>,
        legacy_billing_account_identifier_for_reservation_owner: i64,
        legacy_billing_account_identifier_for_reservation_sender: i64,
    }
    // PostgreSQL index names share a namespace across all tables.
    // When the first table releases a name, the second can reuse it.
    #[derive(Model)]
    #[model(
        name = "payment.Transfer",
        table = "billing_invoice_reservations_long_target"
    )]
    struct Plain {
        id: Key<Self>,
        legacy_billing_account_identifier_for_reservation_owner: i64,
    }
    #[derive(Model)]
    #[model(
        name = "payment.Transfer",
        table = "billing_invoice_reservations_long_target"
    )]
    struct Transferred {
        id: Key<Self>,
        #[column(unique)]
        legacy_billing_account_identifier_for_reservation_owner: i64,
    }
    let old = copy(base).model::<Later>().model::<Plain>();
    record(&old, "initial")?;
    pool.migrate(&old, "apply").await?;
    let both = copy(base).model::<Both>().model::<Plain>();
    record(&both, "both")?;
    pool.migrate(&both, "apply").await?;
    let names = || {
        db::query_as::<(String, String)>(
            "SELECT a.attname::text, c.conname::text FROM pg_constraint c
        JOIN pg_attribute a ON a.attrelid=c.conrelid AND c.conkey=ARRAY[a.attnum]
        WHERE c.conrelid='billing_invoice_reservations_long_source'::regclass AND c.contype='u'
        ORDER BY a.attnum",
        )
    };
    let original = names().fetch_all(pool).await?;
    assert_eq!(original.len(), 2);
    assert_ne!(original[0].1, original[1].1);
    let neither = copy(base).model::<Neither>().model::<Transferred>();
    record(&neither, "transfer")?;
    pool.migrate(&neither, "apply").await?;
    assert!(names().fetch_all(pool).await?.is_empty());
    let reused:String=db::query_scalar("SELECT conname::text FROM pg_constraint WHERE conrelid='billing_invoice_reservations_long_target'::regclass AND contype='u'").fetch_one(pool).await?;
    assert!(original.iter().any(|(_, name)| *name == reused));
    if named {
        let (undo, _) = neither.named_target("payment", "transfer", true)?;
        pool.migrate(&undo, "revert").await?;
    } else {
        pool.migrate(&neither, "revert").await?;
    }
    assert_eq!(names().fetch_all(pool).await?, original);
    pool.migrate(&neither, "check")
        .await
        .expect_err("reverted migration must be pending");
    pool.migrate(&neither, "apply").await?;
    pool.migrate(&neither, "check").await?;
    Ok(neither)
}
