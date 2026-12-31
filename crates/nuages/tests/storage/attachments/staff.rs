use nuages::{Client, TestResponse, prelude::*};

#[derive(Model)]
#[model(name = "desk.Manual", table = "desk_manual", audit = Required)]
#[schema(fields(id, title, version))]
struct Manual {
    id: Key<Self>,
    title: String,
    version: Revision,
    #[file(max_bytes = 1024, label = "Source file", read = public_slot)]
    source: File<Self>,
    #[cfg(feature = "images")]
    #[image]
    cover: Image<Self>,
}

// Keep the slot itself unrestricted to exercise the staff route's gate.
// Both virtual references must name the same stored row on every check.
fn public_slot(row: &Manual, _: Option<&Actor>) -> bool {
    assert_eq!(row.source.owner(), row.id);
    #[cfg(feature = "images")]
    assert_eq!(row.cover.owner(), row.id);
    true
}

impl Policy for Manual {
    const STAFF_PERMISSIONS: bool = true;
    fn can_manage(actor: &Actor) -> bool {
        actor.username != "observer"
    }
}

const DETAIL: &str = "/staff/manuals/1/";
const PATH: &str = "/staff/manuals/1/files/";
const ORIGIN: &str = "http://localhost:8000";

pub(super) async fn submit(
    editor: &mut Client,
    path: &str,
    revision: u8,
    name: &str,
    bytes: &[u8],
    csrf: bool,
) -> Result<TestResponse> {
    let token = if csrf {
        editor.csrf().await?
    } else {
        "bad".into()
    };
    let mut body = format!(
        "--files\r\nContent-Disposition: form-data; name=\"csrf\"\r\n\r\n{token}\r\n\
         --files\r\nContent-Disposition: form-data; name=\"version\"\r\n\r\n{revision}\r\n\
         --files\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"manual.bin\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--files--\r\n");
    editor
        .raw(
            "POST",
            path,
            &[
                ("origin", ORIGIN),
                ("content-type", "multipart/form-data; boundary=files"),
            ],
            &body,
        )
        .await
}

fn linked(html: &str, attr: &str, prefix: &str) -> String {
    let html = html.replace("&#x2f;", "/");
    let value = html
        .split_once(&format!("{attr}=\"{prefix}"))
        .unwrap_or_else(|| panic!("missing {attr} for {prefix}"))
        .1;
    format!("{prefix}{}", value.split('"').next().unwrap())
}

pub(super) async fn exercise() -> Result<()> {
    const MANUALS: ResourceHandle<Manual> = ResourceHandle::new("desk.manuals");
    let app = App::new("Manuals")
        .origin(ORIGIN)
        .accounts(Accounts::username())
        .admin_site("/staff/")
        .admin(|admin| {
            admin.resource(MANUALS);
        })
        .file_storage(FileStorage::local())
        .mount(MANUALS.builder().model_media())
        .test()
        .await?;
    let mut editor = app
        .staff::<Manual>(
            "editor",
            &[Permission::View, Permission::Add, Permission::Change],
        )
        .await?;
    // Change permission alone cannot override the administrator's can_manage.
    let mut observer = app
        .staff::<Manual>("observer", &[Permission::View, Permission::Change])
        .await?;
    let mut other = app.user("other").await?;
    editor
        .post_form("/staff/manuals/add/", &[("title", "Workshop")])
        .await?
        .expect_status(303);
    editor
        .get("/api/manuals/1/files/")
        .await?
        .expect_status(404);
    let detail = editor.get(DETAIL).await?.expect_status(200);
    assert!(detail.text()?.contains("name=\"source\""));
    let change = editor
        .get("/staff/manuals/1/change/")
        .await?
        .expect_status(200);
    let change = change.text()?.replace("&#x2f;", "/");
    assert!(change.contains(PATH));
    submit(&mut editor, PATH, 1, "source", b"one", false)
        .await?
        .expect_status(403);
    submit(&mut observer, PATH, 1, "source", b"one", true)
        .await?
        .expect_status(403);
    let saved = submit(&mut editor, PATH, 1, "source", b"one", true)
        .await?
        .expect_status(303);
    assert_eq!(saved.header("location"), Some(DETAIL));
    submit(&mut editor, PATH, 1, "source", b"stale", true)
        .await?
        .expect_status(409);
    let page = observer.get(DETAIL).await?.expect_status(200);
    assert!(!page.text()?.contains("multipart/form-data"));
    let download = linked(page.text()?, "href", PATH);
    assert_eq!(
        observer.get(&download).await?.expect_status(200).bytes(),
        b"one"
    );
    app.client().get(&download).await?.expect_status(401);
    other.get(&download).await?.expect_status(403);
    let remove = format!("{download}delete/");
    observer
        .post_form(&remove, &[("version", "2")])
        .await?
        .expect_status(403);
    editor
        .post_form(&remove, &[("version", "2")])
        .await?
        .expect_status(303);
    editor.get(&download).await?.expect_status(404);

    #[cfg(feature = "images")]
    {
        use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};
        let mut image = Vec::new();
        PngEncoder::new(&mut image)
            .write_image(&[5, 10, 20, 255], 1, 1, ColorType::Rgba8.into())
            .unwrap();
        let cover = format!("{DETAIL}cover/");
        assert!(change.contains(&cover));
        submit(&mut observer, &cover, 3, "file", &image, true)
            .await?
            .expect_status(403);
        let saved = submit(&mut editor, &cover, 3, "file", &image, true)
            .await?
            .expect_status(303);
        assert_eq!(saved.header("location"), Some(DETAIL));
        let page = observer.get(DETAIL).await?.expect_status(200);
        let thumb = linked(page.text()?, "src", &cover);
        observer.get(&thumb).await?.expect_status(200);
        other.get(&thumb).await?.expect_status(403);
        let public = thumb.replace("/staff/manuals/", "/");
        app.client().get(&public).await?.expect_status(404);
        let delete = format!("{cover}delete/");
        editor
            .post_form(&delete, &[("version", "4")])
            .await?
            .expect_status(303);
        editor.get(&thumb).await?.expect_status(404);
    }

    let audit = app.audit("desk.manuals", 1).await?;
    let expected = [
        "create",
        "files.set",
        "files.remove",
        #[cfg(feature = "images")]
        "cover.set",
        #[cfg(feature = "images")]
        "cover.remove",
    ];
    assert_eq!(
        audit
            .iter()
            .map(|row| row.action.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    app.close().await
}
