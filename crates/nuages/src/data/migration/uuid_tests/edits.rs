//! Edit existing UUID rows in place, including a regular integer field
//! which will later become a reference. The primary keys never change.
use super::super::{Migrations, Upgrade};
use crate::{
    Error, Result,
    data::{Key, Model, Ref, UuidKey, UuidRef},
    db::{self, Dialect, Pool},
};

#[derive(Model)]
#[model(name = "desk.Zone", table = "ue_zone")]
struct Zone {
    id: Key<Self>,
    label: String,
}

#[derive(Model)]
#[model(name = "desk.Line", table = "ue_line", index(units))]
struct Original {
    id: UuidKey<Self>,
    old_label: String,
    old_quantity: i64,
    #[column(max_len = 8)]
    memo: String,
    units: i64,
    seats: i64,
    #[column(default = false)]
    visible: bool,
    zone_id: Option<i64>,
}

macro_rules! revised {
    ($name:ident, $($zone:tt)*) => {
        #[derive(Model)]
        #[model(name = "desk.Line", table = "ue_line", index(units))]
        struct $name {
            id: UuidKey<Self>,
            label: String,
            quantity: i64,
            #[column(max_len = 24)]
            memo: String,
            units: i64,
            #[column(min = 1)]
            seats: i64,
            #[column(default = true)]
            visible: bool,
            #[column(default = false)]
            paid: bool,
            #[column(max_len = 3)]
            currency: String,
            units_copy: i64,
            #[column(max_len = 20)]
            units_text: String,
            $($zone)*
        }
    };
}
revised!(Edited, zone_id: Option<i64>);
revised!(Linked, #[column(on_delete = Restrict)] zone: Option<Ref<Zone>>);

#[derive(Model)]
#[model(name = "desk.Claim", table = "ue_claim")]
struct Claim {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    line: UuidRef<Original>,
}

const A: &str = "03d40e7c-595b-4180-9793-901106378f0f";
const B: &str = "e9bd59fb-b7c4-4373-91ca-0945dcf48de0";
const C: &str = "b3347c68-8037-4b96-8138-340c0774053c";

fn history<M: Model>(base: &Migrations) -> Migrations {
    Migrations {
        path: base.path.clone(),
        models: base.models.clone(),
        modules: base.modules.clone(),
    }
    .model::<Zone>()
    .model::<M>()
    .model::<Claim>()
}

fn edits() -> [Upgrade; 9] {
    [
        Upgrade::rename::<Edited>("old_label", "label"),
        Upgrade::rename::<Edited>("old_quantity", "quantity"),
        Upgrade::widen::<Edited>("memo"),
        Upgrade::fill::<Edited>("currency", "KRW"),
        Upgrade::fill_bool::<Edited>("paid", true),
        Upgrade::copy::<Edited>("units", "units_copy"),
        Upgrade::copy::<Edited>("units", "units_text"),
        Upgrade::minimum::<Edited>("seats"),
        Upgrade::bool_default::<Edited>("visible"),
    ]
}

#[test]
fn edits_do_not_convert_or_repurpose_a_primary_key() -> Result<()> {
    let root = tempfile::tempdir()?;
    let base = Migrations::new(root.path());
    let old = history::<Original>(&base);
    let new = history::<Edited>(&base);
    let before = old.schema()?;
    let mut after = new.schema()?;
    let steps = super::super::upgrade::requested(&before, &mut after, &edits())?;
    assert!(super::super::upgrade::replay(&before, &after, &steps)?);
    after
        .models
        .get_mut(Edited::NAME)
        .unwrap()
        .columns
        .iter_mut()
        .find(|c| c.name == "id")
        .unwrap()
        .kind = crate::data::Kind::Key;
    assert!(super::super::upgrade::replay(&before, &after, &steps).is_err());
    old.make()?;
    let mut invalid = edits();
    invalid[5] = Upgrade::copy::<Edited>("id", "units_copy");
    assert!(matches!(new.make_with(&invalid), Err(Error::Schema(_))));
    assert!(old.make()?.is_none());
    Ok(())
}

async fn apply(pool: &Pool, history: &Migrations) -> Result<()> {
    pool.migrate(history, "plan").await?;
    #[cfg(any(feature = "mysql", feature = "postgres"))]
    if pool.dialect() != Dialect::Sqlite {
        super::super::server::tests::interrupt_uuid_edit(pool, history).await?;
    }
    pool.migrate(history, "apply").await?;
    pool.migrate(history, "check").await?;
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &Migrations,
) -> Result<Migrations> {
    let old = history::<Original>(base);
    old.make()?;
    pool.migrate(&old, "apply").await?;
    db::query("INSERT INTO ue_zone(label) VALUES ('Hall')")
        .execute(pool)
        .await?;
    db::query(
        "INSERT INTO ue_line(id,old_label,old_quantity,memo,units,seats,zone_id)
         SELECT ?,'first',2,'held',-7,0,id FROM ue_zone",
    )
    .bind(A)
    .execute(pool)
    .await?;
    db::query(
        "INSERT INTO ue_line(id,old_label,old_quantity,memo,units,seats,zone_id)
         VALUES (?,'second',1,'ready',?,1,987654)",
    )
    .bind(B)
    .bind(i64::MIN)
    .execute(pool)
    .await?;
    db::query("INSERT INTO ue_claim(id,line_id) VALUES (?,?)")
        .bind(C)
        .bind(A)
        .execute(pool)
        .await?;

    let revised = history::<Edited>(base);
    let path = revised.make_with(&edits())?.unwrap();
    let source = std::fs::read(&path)?;
    let status = pool.migrate(&revised, "status").await?;
    assert!(matches!(
        pool.migrate(&revised, "apply").await,
        Err(Error::Schema(_))
    ));
    assert_eq!(pool.migrate(&revised, "status").await?, status);
    db::query("UPDATE ue_line SET seats=1 WHERE id=?")
        .bind(A)
        .execute(pool)
        .await?;
    if pool.dialect() == Dialect::Sqlite {
        // Force the replacement to fail after copying the rows.
        db::query("CREATE VIEW ue_report AS SELECT old_quantity FROM ue_line")
            .execute(pool)
            .await?;
        assert!(pool.migrate(&revised, "apply").await.is_err());
        assert_eq!(pool.migrate(&revised, "status").await?, status);
        db::query("DROP VIEW ue_report").execute(pool).await?;
    }
    apply(pool, &revised).await?;
    assert_eq!(std::fs::read(path)?, source);
    let rows: Vec<(String, i64, i64, String)> = db::query_as(
        "SELECT id,units,units_copy,units_text FROM ue_line
         WHERE visible=0 AND paid=1 AND currency='KRW' ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    assert_eq!(
        rows,
        [(A, -7), (B, i64::MIN)].map(|(key, n)| (key.to_owned(), n, n, n.to_string()))
    );
    db::query(
        "INSERT INTO ue_line(id,label,quantity,memo,units,seats,currency,units_copy,units_text)
         VALUES (?,'third',1,'over eight characters',3,1,'USD',4,'5')",
    )
    .bind(C)
    .execute(pool)
    .await?;
    let new_id: String = db::query_scalar("SELECT id FROM ue_line WHERE visible=1 AND paid=0")
        .fetch_one(pool)
        .await?;
    assert_eq!(new_id, C);
    assert!(
        db::query("UPDATE ue_line SET seats=0 WHERE id=?")
            .bind(C)
            .execute(pool)
            .await
            .is_err()
    );

    let linked = history::<Linked>(base);
    linked.make_with(&[Upgrade::foreign_key::<Linked>("zone_id")])?;
    for command in ["plan", "apply"] {
        let Err(Error::Schema(reason)) = pool.migrate(&linked, command).await else {
            panic!("expected an orphan diagnostic");
        };
        assert!(reason.contains(B) && !reason.contains("987654"), "{reason}");
    }
    db::query("UPDATE ue_line SET zone_id=NULL WHERE id=?")
        .bind(B)
        .execute(pool)
        .await?;
    apply(pool, &linked).await?;
    assert!(matches!(
        db::query("DELETE FROM ue_zone")
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    revised.make_with(&[Upgrade::foreign_key::<Edited>("zone_id")])?;
    apply(pool, &revised).await?;
    let zone: i64 = db::query_scalar("SELECT id FROM ue_zone")
        .fetch_one(pool)
        .await?;
    db::query("DELETE FROM ue_zone").execute(pool).await?;
    let kept: (String, String, i64, i64) = db::query_as(
        "SELECT l.id,l.label,l.quantity,l.zone_id FROM ue_line l JOIN ue_claim c ON c.line_id=l.id
         WHERE c.id=?",
    )
    .bind(C)
    .fetch_one(pool)
    .await?;
    assert_eq!(kept, (A.into(), "first".into(), 2, zone));
    assert!(matches!(
        db::query("DELETE FROM ue_line WHERE id=?")
            .bind(A)
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    Ok(revised)
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn uuid_edits_keep_existing_links_and_replay_on_empty_storage() -> Result<()> {
    use sqlx::Connection;
    let root = tempfile::tempdir()?;
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(root.path().join("edits.sqlite"))
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = Pool::from(sqlx::SqlitePool::connect_with(options).await?);
    let base = Migrations::new(root.path().join("migrations"));
    let current = exercise(&pool, &base).await?;
    pool.close().await;
    let mut empty = sqlx::SqliteConnection::connect("sqlite::memory:").await?;
    current.apply(&mut empty).await?;
    current.check(&mut empty).await?;
    assert!(matches!(
        current.revert(&mut empty).await,
        Err(Error::Schema(_))
    ));
    current.check(&mut empty).await
}
