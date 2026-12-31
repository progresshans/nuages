//! Exercise the public API, real router and private store. Each run uses an
//! independent database and credentials; server runs require ./db test.
use nuages::{Client, prelude::*};
use serde_json::json;

mod organization;
#[cfg(feature = "sqlite")]
mod recovery;
#[cfg(feature = "sqlite")]
mod visibility;

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn local_documents_and_images_follow_owner_key_visibility() -> Result<()> {
    visibility::exercise().await
}

#[cfg(all(feature = "sqlite", feature = "html"))]
mod staff;

#[cfg(all(feature = "sqlite", feature = "html"))]
#[tokio::test]
async fn local_documents_and_covers_stay_on_the_staff_site() -> Result<()> {
    staff::exercise().await
}

#[derive(Model)]
#[model(name="desk.Entry",table="desk_entry",audit=Required)]
#[schema(fields(id, title, visible, revision))]
struct Entry {
    id: UuidKey<Self>,
    // Interleaving virtual and stored fields must not shift SQL columns.
    #[file(slot = "documents", max_count = 2, max_bytes = 64, label = "Applications",
        read = |_, actor| actor.is_some_and(Actor::is_staff),
        validate = |_, bytes| if bytes.starts_with(b"form") {
            Ok(())
        } else {
            Err(Error::UnsupportedMedia)
        })]
    applications: File<Self>,
    title: String,
    visible: bool,
    revision: Revision,
    #[file(max_bytes = 32, label = "Poster")]
    poster: File<Self>,
}

impl Policy for Entry {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(Actor::is_staff) {
            Filter::all()
        } else {
            Self::VISIBLE.eq(true)
        }
    }
    fn can_create(actor: &Actor) -> bool {
        actor.is_staff()
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        actor.is_staff() && matches!(action, Action::Edit | Action::Delete)
    }
}

fn entries() -> Resource<Entry> {
    let entries = Resource::new()
        .name("desk.entries")
        .api("/api/entries/")
        .model_media();
    #[cfg(feature = "html")]
    let entries = entries.pages("/entries/");
    entries
}

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":name,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

fn build(storage: FileStorage) -> App {
    let app = App::new("Desk")
        .accounts(Accounts::username())
        .file_storage(storage)
        .mount(entries())
        .mount(
            Resource::<Entry>::new()
                .name("desk.alias")
                .api("/api/alias/"),
        );
    organization::register(app)
}

#[test]
fn reject_ambiguous_authority_and_invalid_limits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let reserved = entries().action(Action::named("files.remove"), "erase", |_| Ok(vec![]));
    assert!(matches!(
        App::new("Desk")
            .accounts(Accounts::username())
            .mount(reserved)
            .project(root.path()),
        Err(Error::Schema(_))
    ));
    let configure = |slot| {
        App::new("Desk")
            .accounts(Accounts::username())
            .mount(entries())
            .mount(
                Resource::<Entry>::new()
                    .name("desk.another")
                    .api("/api/other/")
                    .attachment(slot),
            )
            .project(root.path())
    };
    for (name, count, size) in [
        ("documents", 1, 8),
        ("version", 1, 8),
        ("empty", 0, 8),
        ("huge", 2, usize::MAX),
    ] {
        assert!(matches!(
            configure(Attachment::new(name, count, size, |_, _| true)),
            Err(Error::Schema(_))
        ));
    }
    assert!(matches!(
        build(FileStorage::local().max_concurrent(0)).project(root.path()),
        Err(Error::Schema(_))
    ));
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn local_documents() -> Result<()> {
    exercise(None, FileStorage::local(), true).await
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn local_documents_bind_owners_without_consuming_join_columns() -> Result<()> {
    #[derive(Model)]
    #[model(name = "media.Folder", table = "media_folder")]
    struct Folder {
        id: Key<Self>,
        name: String,
    }
    #[derive(Model)]
    #[model(name = "media.Asset", table = "media_asset")]
    struct Asset {
        title: String,
        #[file(slot = "source", max_bytes = 40)]
        document: File<Self>,
        #[column(on_delete = Restrict)]
        folder: Ref<Folder>,
        id: UuidKey<Self>,
        #[cfg(feature = "images")]
        #[image(options = ImageOptions::default)]
        picture: Image<Self>,
        version: Revision,
    }
    assert!(Asset::field("document").is_err());
    assert!(Asset::field("picture").is_err());
    let site = App::new("Media")
        .model::<Folder>()
        .model::<Asset>()
        .test()
        .await?;
    site.scope(async {
        let folder = Folder::create([Folder::NAME.set("guides".into())]).await?;
        let asset = Asset::create([
            Asset::TITLE.set("Setup".into()),
            Asset::FOLDER.set(Ref::new(folder.id)),
        ])
        .await?;
        assert_eq!(asset.document.owner(), asset.id);
        let row = nuages::data::assert_queries(1, Asset::with(|a| a.folder).get(asset.id)).await?;
        assert_eq!(row.folder.name, "guides");
        assert_eq!(row.title, "Setup");
        assert_eq!(row.document.owner(), asset.id);
        assert_eq!(row.document.field().name(), "source");
        #[cfg(feature = "images")]
        {
            assert_eq!(row.picture.owner(), asset.id);
            assert_eq!(row.picture.field().name(), "picture");
        }
        Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "requires an isolated database via ./db test"]
async fn isolated_documents() -> Result<()> {
    exercise(
        Some(super::isolated::database_url()?),
        FileStorage::local(),
        true,
    )
    .await
}

#[cfg(all(feature = "s3", feature = "sqlite"))]
#[tokio::test]
#[ignore = "requires a private pre-created loopback S3 test bucket"]
async fn s3_documents() -> Result<()> {
    let get = |name| std::env::var(name).map_err(|_| Error::Invalid("loopback S3 fixture"));
    let endpoint = get("NUAGES_TEST_S3_ENDPOINT")?;
    let url = url::Url::parse(&endpoint).map_err(|_| Error::Invalid("S3 test endpoint"))?;
    if !matches!(url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback()) {
        return Err(Error::Invalid("loopback S3 test endpoint required"));
    }
    let storage = FileStorage::s3(
        &endpoint,
        &get("NUAGES_TEST_S3_BUCKET")?,
        "us-east-1",
        &get("NUAGES_TEST_S3_ACCESS_KEY")?,
        &get("NUAGES_TEST_S3_SECRET_KEY")?,
    )?;
    // Exercise both the small conditional PUT and the streamed PUT.
    exercise(None, storage.memory_threshold_bytes(6), false).await
}

async fn exercise(url: Option<String>, storage: FileStorage, local: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = build(storage);
    if let Some(url) = &url {
        app = app.database_url(url);
    }
    let project = app.project(dir.path())?;
    let spec = project.describe();
    let fields = &spec["paths"]["/api/entries/{id}/files/"]["post"]["requestBody"]["content"]["multipart/form-data"]
        ["schema"]["properties"];
    assert_eq!(fields["documents"]["maxItems"], 2);
    assert_eq!(fields["poster"]["x-max-bytes"], 32);
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let auth = app.auth()?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let owner = auth.create_user("owner", &password).await?;
    let peer = auth.create_user("reviewer", &password).await?;
    auth.set_staff(owner.id, true).await?;
    auth.set_staff(peer.id, true).await?;
    let mut editor = login(&app, "owner", &password).await?;
    let mut reviewer = login(&app, "reviewer", &password).await?;
    let mut guest = app.client();
    let created = editor
        .post_json("/api/entries/", json!({"title":"Jazz","visible":true}))
        .await?
        .expect_status(201)
        .json()?;
    let id = created["id"].as_str().unwrap();
    let path = format!("/api/entries/{id}/files/");
    let poster = [("poster", "event.png", b"poster".as_slice())];
    for (slot, name, body, status) in [
        ("unknown", "first.txt", b"form".as_slice(), 400),
        ("documents", "../first.txt", b"form", 422),
        ("documents", "pickup\u{2028}guide.txt", b"form", 422),
        ("documents", "pickup\u{2029}guide.txt", b"form", 422),
        ("documents", "first.txt", b"bad", 415),
        ("poster", "first.txt", b"", 422),
        ("poster", "first.txt", &[1u8; 33], 413),
    ] {
        editor
            .upload_files(&path, 1, &[(slot, name, body)])
            .await?
            .expect_status(status);
    }
    editor
        .upload_files(&path, 1, &[poster[0], poster[0]])
        .await?
        .expect_status(422);
    editor
        .raw(
            "POST",
            &path,
            &[("origin", "http://127.0.0.1:8000")],
            b"bad",
        )
        .await?
        .expect_status(403);
    guest
        .upload_files(&path, 1, &poster)
        .await?
        .expect_status(401);
    let saved = editor
        .upload_files(
            &path,
            1,
            &[
                ("documents", "first.txt", b"form A"),
                ("documents", "second.txt", b"form B"),
                poster[0],
            ],
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(saved["version"], 2);
    assert_eq!(saved["files"].as_array().unwrap().len(), 3);
    assert_eq!(editor.get(&path).await?.json()?, saved);
    let first = &saved["files"][0];
    let second = &saved["files"][1];
    let public = &saved["files"][2];
    let private_url = first["url"].as_str().unwrap();
    let public_url = public["url"].as_str().unwrap();
    let download = reviewer.get(private_url).await?.expect_status(200);
    assert_eq!(download.bytes(), b"form A");
    assert_eq!(
        download.header("content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(download.header("cache-control"), Some("private, no-store"));
    assert_eq!(download.header("x-content-type-options"), Some("nosniff"));
    assert!(
        download
            .header("content-disposition")
            .unwrap()
            .starts_with("attachment;")
    );
    assert_eq!(
        guest.get(&path).await?.json()?,
        json!({"version":2,"files":[public]})
    );
    guest.get(private_url).await?.expect_status(404);
    assert_eq!(
        guest.get(public_url).await?.expect_status(200).bytes(),
        b"poster"
    );
    assert!(
        guest
            .raw("HEAD", public_url, &[], &[])
            .await?
            .expect_status(200)
            .bytes()
            .is_empty()
    );
    #[cfg(feature = "html")]
    {
        let page = format!("/entries/{id}/");
        let public_page = guest.get(&page).await?.expect_status(200);
        let html = public_page.text()?;
        assert!(
            html.contains("event.png")
                && !html.contains("first.txt")
                && !html.contains("Applications")
        );
        let page = editor.get(&page).await?.expect_status(200);
        assert!(page.text()?.contains("first.txt") && page.text()?.contains("Applications"));
    }
    let reference = AttachmentRef {
        resource: "desk.entries",
        owner: id,
        version: 2,
        slot: "documents",
        organization: None,
    };
    let files = app.attachments_for(peer.id, reference).await?;
    assert_eq!(files.len(), 2);
    assert_eq!(files[1].bytes, b"form B");
    assert!(matches!(
        app.attachment_for(peer.id, reference, public["id"].as_str().unwrap())
            .await,
        Err(Error::NotFound)
    ));
    let mut stream = app
        .attachment_stream_for(peer.id, reference, &files[1].id)
        .await?;
    assert_eq!(stream.size, 6);
    assert_eq!(
        stream.next_chunk().await?.as_deref(),
        Some(b"form B".as_slice())
    );
    assert!(stream.next_chunk().await?.is_none());
    assert_eq!(
        app.attachment_for(peer.id, reference, &files[0].id)
            .await?
            .bytes,
        b"form A"
    );
    editor
        .upload_files(&path, 1, &poster)
        .await?
        .expect_status(409);
    #[cfg(feature = "sqlite")]
    if local && url.is_none() {
        recovery::rollback(&project, &mut editor, &path, &saved).await?;
    }
    let newest = editor
        .upload_files(&path, 2, &poster)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(newest["files"].as_array().unwrap().len(), 1);
    assert_ne!(newest["files"][0]["id"], public["id"]);
    guest.get(public_url).await?.expect_status(404);
    editor.get(private_url).await?.expect_status(200);
    assert!(matches!(
        app.attachments_for(peer.id, reference).await,
        Err(Error::StaleVersion)
    ));
    assert!(matches!(
        app.attachment_stream_for(peer.id, reference, &files[0].id)
            .await,
        Err(Error::StaleVersion)
    ));

    // Contend for the same revision with two valid sessions. Only one set
    // can be current. The loser's compensation must not delete that winner.
    let left = [("poster", "left.txt", b"left".as_slice())];
    let right = [("poster", "right.txt", b"right".as_slice())];
    let (a, b) = tokio::join!(
        editor.upload_files(&path, 3, &left),
        reviewer.upload_files(&path, 3, &right)
    );
    let (a, b) = (a?, b?);
    let winning = match (a.status(), b.status()) {
        (200, 409) => a.json()?,
        (409, 200) => b.json()?,
        status => panic!("unexpected concurrent upload statuses {status:?}"),
    };
    assert_eq!(winning["version"], 4);
    let url = winning["files"][0]["url"].as_str().unwrap();
    guest.get(url).await?.expect_status(200);
    auth.set_staff(peer.id, false).await?;
    reviewer.get(private_url).await?.expect_status(404);
    let latest = AttachmentRef {
        version: 4,
        ..reference
    };
    assert!(matches!(
        app.attachments_for(peer.id, latest).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        app.attachment_stream_for(peer.id, latest, &files[0].id)
            .await,
        Err(Error::NotFound)
    ));
    auth.set_active(peer.id, false).await?;
    assert!(matches!(
        app.attachments_for(
            peer.id,
            AttachmentRef {
                slot: "poster",
                ..latest
            }
        )
        .await,
        Err(Error::NotFound)
    ));
    editor
        .delete(&format!("{private_url}?version=4"))
        .await?
        .expect_status(204);
    editor.get(private_url).await?.expect_status(404);
    editor
        .get(second["url"].as_str().unwrap())
        .await?
        .expect_status(200);
    let history = app
        .audit_key::<Entry>("desk.entries", id.parse::<UuidKey<Entry>>()?)
        .await?;
    let actions = history
        .iter()
        .map(|e| e.action.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        actions,
        [
            "create",
            "files.set",
            "files.set",
            "files.set",
            "files.remove"
        ]
    );
    assert_eq!(history[4].version, Some(5));
    assert_eq!(history[1].fields, ["files"]);
    // An unrelated resource over the same table can delete the owner.
    editor
        .delete(&format!("/api/alias/{id}/?revision=5"))
        .await?
        .expect_status(204);
    guest.get(url).await?.expect_status(404);
    assert_eq!(app.cleanup().await?, 0);
    if local {
        assert_eq!(
            dir.path().join(".local/files/objects").read_dir()?.count(),
            0
        );
    }
    organization::exercise(&app, &owner, &mut editor).await?;
    app.close().await;
    let restarted = project.start().await?;
    restarted.client().get(url).await?.expect_status(404);
    restarted.close().await;
    Ok(())
}
