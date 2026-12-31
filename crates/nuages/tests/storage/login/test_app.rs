use nuages::{mail::Mailer, prelude::*};
use serde_json::json;

struct Person;
impl Entity for Person {
    const TABLE: &'static str = "directory_person";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
    const KEY_KIND: Kind = Kind::UuidKey;
}

#[derive(Model)]
#[model(name = "desk.Notice", table = "desk_notice")]
#[schema(fields(id, title, version))]
struct Notice {
    id: Key<Self>,
    title: String,
    version: Revision,
}

impl Policy for Notice {
    const STAFF_PERMISSIONS: bool = true;
}

#[tokio::test]
async fn fixtures_own_their_database_and_keep_identity_grants_and_sessions() -> Result<()> {
    let outside = tempfile::tempdir()?;
    let file = outside.path().join("existing.sqlite3");
    std::fs::write(&file, b"untouched")?;
    let url = format!("sqlite://{}?mode=rwc", file.display());
    let site = || {
        App::new("Desk")
            .database_url(&url)
            .origin("https://desk.example.test")
            .accounts(Accounts::username().uuid_identity::<Person>())
            .mount(
                Resource::<Notice>::new()
                    .name("desk.notices")
                    .api("/notices/"),
            )
    };
    let one = site().test().await?;
    let two = site().test().await?;
    assert_ne!(one.database_path(), two.database_path());
    let database = one.database_path().to_owned();
    assert!(database.is_file());
    let mut writer = one
        .staff::<Notice>("editor", &[Permission::View, Permission::Add])
        .await?;
    let mut reader = two.staff::<Notice>("editor", &[Permission::View]).await?;
    let first = one.auth()?.find_user("editor").await?.public_id();
    assert!(matches!(first, ObjectId::Uuid(_)));
    assert_ne!(first, two.auth()?.find_user("editor").await?.public_id());
    let session = "/api/session/";
    assert_eq!(
        writer.get(session).await?.json()?["user"]["id"],
        first.to_string()
    );
    assert!(one.client().get(session).await?.json()?["user"].is_null());

    let data = json!({"title":"First notice"});
    writer
        .post_json("/notices/", data.clone())
        .await?
        .expect_status(201);
    reader
        .post_json("/notices/", data)
        .await?
        .expect_status(403);
    assert_eq!(
        writer.get("/notices/").await?.json()?["items"][0]["title"],
        "First notice"
    );
    one.close().await?;
    assert!(!database.exists());
    assert_eq!(
        reader.get("/notices/").await?.expect_status(200).json()?["items"],
        json!([])
    );
    two.close().await?;
    assert_eq!(std::fs::read(&file)?, b"untouched");
    assert_eq!(std::fs::read_dir(outside.path())?.count(), 1);
    Ok(())
}

#[tokio::test]
async fn persistent_or_external_account_mail_requires_an_explicit_test_setup() -> Result<()> {
    let outside = tempfile::tempdir()?;
    let mailbox = outside.path().join("persistent");
    for accounts in [
        Accounts::username().mailbox_dir(&mailbox),
        Accounts::username().mailer(Mailer::provider(|_| async { Ok(()) })),
    ] {
        let fixture = App::new("Mail").accounts(accounts).test().await;
        assert!(
            matches!(fixture, Err(Error::Schema(message)) if message.contains("local_mailbox"))
        );
    }
    assert!(!mailbox.exists());
    let app = App::new("Mail")
        .accounts(Accounts::username().local_mailbox().reset_url("/reset/"))
        .test()
        .await?;
    let reader = app
        .test_verified_user("reader", "reader@example.test")
        .await?;
    reader.login().await?;
    app.auth()?.request_reset("reader").await?;
    let mail = app.take_account_mail()?;
    assert_eq!(mail.len(), 1);
    assert!(mail[0].to == "reader@example.test");
    assert!(app.take_account_mail()?.is_empty());
    app.close().await
}

#[cfg(any(feature = "redis", feature = "s3"))]
#[tokio::test]
async fn external_storage_and_caches_are_refused_before_start() -> Result<()> {
    #[cfg(feature = "redis")]
    {
        let cache = Cache::redis(
            "desk",
            "redis://127.0.0.1:1",
            std::time::Duration::from_secs(1),
        )?;
        let fixture = App::new("Desk").cache(cache).test().await;
        assert!(
            matches!(fixture, Err(Error::Schema(message)) if message.contains("in-memory cache"))
        );
    }
    #[cfg(feature = "s3")]
    {
        let files = FileStorage::s3(
            "https://storage.example.test",
            "unused",
            "local",
            "unused",
            "unused",
        )?;
        let fixture = App::new("Desk").file_storage(files).test().await;
        assert!(
            matches!(fixture, Err(Error::Schema(message)) if message.contains("local file storage"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn authenticated_reports_do_not_require_or_enable_service_writes() -> Result<()> {
    let report = Route::post(
        "desk.preview",
        "/preview/",
        || json!({"type":"object"}),
        || json!({"type":"boolean"}),
        |ctx| async move {
            let visible = ctx
                .read(async {
                    assert!(matches!(Notice::count().await, Err(Error::Forbidden)));
                    Command::with(async |db| {
                        assert!(db.is_read_only());
                        assert!(matches!(db.after_commit(|| {}), Err(Error::Forbidden)));
                        assert!(matches!(
                            db.record(Key::<Notice>::new(1)?, "preview", &[], 1, false)
                                .await,
                            Err(Error::Forbidden)
                        ));
                        Ok(db.actor().can_model::<Notice>(Permission::View))
                    })
                    .await
                })
                .await?;
            assert!(matches!(ctx.command().await, Err(Error::Schema(_))));
            ctx.json(visible)
        },
    );
    let site = App::new("Reports")
        .accounts(Accounts::username())
        .mount(Resource::<Notice>::new().name("desk.notices").default_api())
        .route(report)
        .test()
        .await?;
    site.client()
        .post_json("/preview/", json!({}))
        .await?
        .expect_status(401);
    let user = site.test_user("operator").await?;
    let id = Key::<User>::new(user.id())?;
    assert!(matches!(site.command(id).await, Err(Error::Schema(_))));
    site.auth()?.set_staff(user.id(), true).await?;
    site.auth()?
        .set_model_permissions::<Notice>(user.id(), &[Permission::View])
        .await?;
    let mut logged_in = user.login().await?;
    let answer = logged_in.post_json("/preview/", json!({})).await?;
    assert_eq!(answer.expect_status(200).json()?, true);
    let mut snapshot = user.snapshot().await?;
    assert!(snapshot.is_read_only());
    assert_eq!(
        snapshot.resource::<Notice>("desk.notices")?.count().await?,
        0
    );
    snapshot.commit().await?;
    site.close().await
}

#[tokio::test]
async fn verified_accounts_are_atomic_and_reports_recheck_uuid_grants() -> Result<()> {
    let app = App::new("Desk")
        .accounts(Accounts::email().uuid_identity::<Person>())
        .mount(
            Resource::<Notice>::new()
                .name("desk.notices")
                .api("/notices/"),
        )
        .test()
        .await?;
    let owner = app
        .test_verified_user("reader", " Reader@Example.test ")
        .await?;
    assert!(matches!(owner.public_id(), ObjectId::Uuid(_)));
    assert!(matches!(
        app.test_verified_user("duplicate", "reader@example.test")
            .await,
        Err(Error::Duplicate)
    ));
    assert!(matches!(
        app.auth()?.find_user("duplicate").await,
        Err(Error::NotFound)
    ));
    assert!(
        app.test_verified_user("invalid", "bad address")
            .await
            .is_err()
    );
    assert!(matches!(
        app.auth()?.find_user("invalid").await,
        Err(Error::NotFound)
    ));
    assert!(app.take_account_mail().is_err());
    let auth = app.auth()?;
    auth.set_staff(owner.id(), true).await?;
    auth.set_model_permissions::<Notice>(owner.id(), &[Permission::View])
        .await?;
    let mut client = owner.login().await?;
    let body = client
        .get("/api/session/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(body["user"]["id"], owner.public_id().to_string());
    let report = owner.snapshot().await?;
    assert!(report.actor().can_model::<Notice>(Permission::View));
    assert_eq!(report.actor().public_id(), owner.public_id());
    report.commit().await?;

    auth.set_model_permissions::<Notice>(owner.id(), &[])
        .await?;
    let report = owner.snapshot().await?;
    assert!(!report.actor().can_model::<Notice>(Permission::View));
    report.commit().await?;
    auth.set_active(owner.id(), false).await?;
    assert!(owner.snapshot().await.is_err());
    assert!(owner.login().await.is_err());
    app.close().await
}
