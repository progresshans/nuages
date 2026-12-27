//! Rehearse missing mappings, failed activation and a restart after each
//! DDL boundary against the real catalog and transaction implementation.
use super::super::{Migrations, Upgrade};
use crate::{
    Error, Result, User,
    auth::{Accounts, Auth},
    data::{Entity, Key, Kind, Model, Ref, UuidKey, UuidRef},
    db::{self, Dialect, Pool},
};

struct Person;
impl Entity for Person {
    const TABLE: &'static str = "switch_people";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
    const KEY_KIND: Kind = Kind::UuidKey;
}

#[derive(Model)]
#[model(name = "switch.Office", table = "switch_office")]
struct Before {
    id: Key<Self>,
    #[column(unique,on_delete=Restrict)]
    owner: Ref<User>,
}

#[derive(Model)]
#[model(name = "switch.Office", table = "switch_office")]
struct After {
    id: Key<Self>,
    #[column(unique,on_delete=Restrict)]
    owner: UuidRef<Person>,
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: Migrations,
) -> Result<Migrations> {
    let prepared = Accounts::username().prepare_uuid_identity::<Person>();
    let before = base
        .module("accounts", prepared.schema()?)
        .module("uuid_identity", prepared.identity_schema()?.unwrap())
        .model::<Before>();
    before.make()?;
    pool.migrate(&before, "apply").await?;
    assert!(matches!(
        prepared.reconcile_identity(pool, false, false).await,
        Err(Error::Schema(_))
    ));
    if pool.dialect() == Dialect::Sqlite {
        // More than two batches, including a short final batch. Inactive
        // accounts can still own rows and historical business records.
        db::query(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<605)
            INSERT INTO nuages_user(username,password_hash,active)
            SELECT 'archived-' || i, 'inactive', 0 FROM n",
        )
        .execute(pool)
        .await?;
    }
    prepared.reconcile_identity(pool, true, false).await?;
    if pool.dialect() == Dialect::Sqlite {
        assert_eq!(
            db::query_scalar::<i64>("SELECT COUNT(DISTINCT id) FROM switch_people")
                .fetch_one(pool)
                .await?,
            605
        );
    }
    let auth = Auth::new(pool.clone(), prepared.clone())?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let first = auth.create_user("original", &password).await?;
    let second = auth.create_user("second", &password).await?;
    let session = auth
        .login(&auth.session(None).await?, "original", &password)
        .await?;
    let person = |id: i64| {
        db::query_scalar::<String>("SELECT id FROM switch_people WHERE principal_id=?").bind(id)
    };
    let id = person(first.id).fetch_one(pool).await?;
    let other = person(second.id).fetch_one(pool).await?;
    for principal in [first.id, second.id] {
        db::query("INSERT INTO switch_office (owner_id) VALUES (?)")
            .bind(principal)
            .execute(pool)
            .await?;
    }
    let highest =
        || db::query_scalar::<i64>("SELECT id FROM switch_office ORDER BY id DESC LIMIT 1");
    let peak = highest().fetch_one(pool).await?;
    db::query("DELETE FROM switch_office WHERE id=?")
        .bind(peak)
        .execute(pool)
        .await?;
    let mut history = before;
    history.models.retain(|(name, _)| *name != Before::NAME);
    let after = history.model::<After>();
    after.make_with(&[Upgrade::account_uuid::<After>("owner")])?;

    // A temporarily missing identity must stop the conversion and leave the
    // existing integer FK intact. Restore that exact mapping before retry.
    db::query("DELETE FROM switch_people WHERE principal_id=?")
        .bind(first.id)
        .execute(pool)
        .await?;
    assert!(matches!(
        pool.migrate(&after, "apply").await,
        Err(Error::Schema(_))
    ));
    assert_eq!(
        db::query_scalar::<i64>("SELECT owner_id FROM switch_office")
            .fetch_one(pool)
            .await?,
        first.id
    );
    db::query("INSERT INTO switch_people(id,principal_id,username) VALUES (?,?,?)")
        .bind(&id)
        .bind(first.id)
        .bind(&first.username)
        .execute(pool)
        .await?;

    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != Dialect::Sqlite {
        super::super::server::tests::account::interrupt(pool, &after, &id, &other).await?;
    }
    // Make the same idle PostgreSQL connection observe both column types.
    // A round-robin test may otherwise re-acquire a new session by chance.
    #[cfg(feature = "postgres")]
    let mut observer = match pool {
        Pool::Postgres(pg, _) => {
            let mut connection = pg.acquire().await?;
            let owner: i64 = sqlx::query_scalar("SELECT owner_id FROM switch_office")
                .fetch_one(&mut *connection)
                .await?;
            assert_eq!(owner, first.id);
            Some(connection)
        }
        #[cfg(any(feature = "mysql", feature = "sqlite"))]
        _ => None,
    };
    pool.migrate(&after, "apply").await?;
    #[cfg(feature = "postgres")]
    if let Some(mut connection) = observer.take() {
        let owner: String = sqlx::query_scalar("SELECT owner_id FROM switch_office")
            .fetch_one(&mut *connection)
            .await?;
        assert_eq!(owner, id);
    }
    let active = prepared.clone().uuid_identity::<Person>();
    assert!(matches!(
        active.reconcile_identity(pool, false, false).await,
        Err(Error::Schema(_))
    ));
    if pool.dialect() == Dialect::Sqlite {
        // Fail the very last DML operation, after revoking old credentials.
        db::query(
            "CREATE TRIGGER stop_activation BEFORE UPDATE ON nuages_identity_state
                   BEGIN SELECT RAISE(ABORT,'activation interrupted'); END",
        )
        .execute(pool)
        .await?;
        assert!(active.reconcile_identity(pool, true, false).await.is_err());
        db::query("DROP TRIGGER stop_activation")
            .execute(pool)
            .await?;
        assert!(auth.existing_session(session.token()).await?.is_some());
    }
    active.reconcile_identity(pool, true, false).await?;
    assert!(
        prepared
            .reconcile_identity(pool, true, false)
            .await
            .is_err()
    );
    let auth = Auth::new(pool.clone(), active.clone())?;
    assert!(auth.existing_session(session.token()).await?.is_none());
    assert_eq!(
        auth.find_user("original").await?.public_id().to_string(),
        id
    );
    assert_eq!(
        db::query_scalar::<String>("SELECT owner_id FROM switch_office")
            .fetch_one(pool)
            .await?,
        id
    );
    let insert =
        |owner: &str| db::query("INSERT INTO switch_office (owner_id) VALUES (?)").bind(owner);
    assert!(matches!(
        insert(&id).execute(pool).await.map_err(Error::from),
        Err(Error::Duplicate)
    ));
    insert(&other).execute(pool).await?;
    assert!(highest().fetch_one(pool).await? > peak);
    pool.migrate(&after, "check").await?;
    Ok(after)
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_account_conversion_and_activation_can_be_retried() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join(".local"))?;
    let pool = crate::Database::sqlite()
        .connect(root.path(), 2, db::Open::Apply)
        .await?;
    exercise(&pool, Migrations::new(root.path().join("migrations"))).await?;
    pool.close().await;
    Ok(())
}
