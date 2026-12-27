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
    let reader = app.test_user("reader").await?;
    app.auth()?
        .set_verified_email(reader.id(), "reader@example.test")
        .await?;
    app.auth()?.request_reset("reader").await?;
    assert!(app.auth()?.take_mail().is_some());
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
