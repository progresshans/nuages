//! Slot permissions, owner visibility and a staff role are independent.
use nuages::{Client, prelude::*};
use serde_json::json;

#[derive(Model)]
#[model(name = "manual.Guide", table = "manual_guide", audit = Required)]
#[schema(fields(id, title, version))]
struct Guide {
    id: Key<Self>,
    title: String,
    version: Revision,
}

impl Policy for Guide {
    const STAFF_PERMISSIONS: bool = true;
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, actor, access| {
        if let Some(actor) = actor {
            if actor.username == "hidden_key" {
                access.hide(Self::ID);
            }
            if actor.username == "hidden_revision"
                || (actor.username == "editor" && row.title == "seal" && row.version.get() > 1)
            {
                access.hide(Self::VERSION);
            }
        }
    });
}

fn resource() -> Resource<Guide> {
    let guides = Resource::new()
        .name("manual.guides")
        .api("/guides/")
        .attachment(Attachment::new("source", 1, 128, |row: &Guide, actor| {
            row.title != "seal_slot"
                || row.version.get() == 1
                || actor.is_some_and(|a| a.username == "reviewer")
        }));
    #[cfg(feature = "images")]
    let guides = guides.cover(ImageOptions::default());
    #[cfg(feature = "html")]
    let guides = guides
        .pages("/manuals/")
        .admin(Admin::at("/staff/manuals/"));
    guides
}

async fn create(user: &mut Client, title: &str) -> Result<String> {
    let row = user
        .post_json("/guides/", json!({"title": title}))
        .await?
        .expect_status(201)
        .json()?;
    Ok(row["id"].as_str().unwrap().into())
}

pub(super) async fn exercise() -> Result<()> {
    let site = App::new("Manuals")
        .origin("http://localhost:8000")
        .accounts(Accounts::username())
        .file_storage(FileStorage::local())
        .mount(resource())
        .test()
        .await?;
    let grants = [Permission::View, Permission::Add, Permission::Change];
    let mut editor = site.staff::<Guide>("editor", &grants).await?;
    let mut reviewer = site.staff::<Guide>("reviewer", &grants).await?;
    let mut masked = site.staff::<Guide>("hidden_revision", &grants).await?;
    let mut unkeyed = site.staff::<Guide>("hidden_key", &grants).await?;
    let id = create(&mut editor, "open").await?;
    let files = format!("/guides/{id}/files/");
    let upload = &[("source", "manual.txt", b"verified".as_slice())];
    let first = editor
        .upload_files(&files, 1, upload)
        .await?
        .expect_status(200)
        .json()?;
    let download = first["files"][0]["url"].as_str().unwrap();
    for user in [&mut masked, &mut unkeyed] {
        user.get(&files).await?.expect_status(404);
        user.get(download).await?.expect_status(404);
        user.upload_files(&files, 2, upload)
            .await?
            .expect_status(404);
        user.delete(&format!("{download}?version=2"))
            .await?
            .expect_status(404);
    }
    assert_eq!(
        editor.get(download).await?.expect_status(200).bytes(),
        b"verified"
    );
    for title in ["seal", "seal_slot"] {
        let owner = create(&mut editor, title).await?;
        let path = format!("/guides/{owner}/files/");
        let response = editor
            .upload_files(&path, 1, upload)
            .await?
            .expect_status(204);
        assert!(response.bytes().is_empty());
        let allowed = reviewer.get(&path).await?.expect_status(200).json()?;
        assert_eq!(allowed["version"], 2);
        assert_eq!(allowed["files"][0]["name"], "manual.txt");
        let audit = site.audit("manual.guides", owner.parse().unwrap()).await?;
        assert_eq!(audit.len(), 2);
        assert_eq!(audit[1].action, "files.set");
    }
    #[cfg(feature = "images")]
    {
        use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};
        let mut image = Vec::new();
        PngEncoder::new(&mut image)
            .write_image(&[4, 5, 6, 255], 1, 1, ColorType::Rgba8.into())
            .unwrap();
        let path = format!("/guides/{id}/cover/");
        let meta = editor
            .upload(&path, 2, &image, "image/png")
            .await?
            .expect_status(200)
            .json()?;
        let thumb = meta["thumbnail_url"].as_str().unwrap();
        for user in [&mut masked, &mut unkeyed] {
            user.get(&path).await?.expect_status(404);
            user.get(thumb).await?.expect_status(404);
            user.upload(&path, 3, &image, "image/png")
                .await?
                .expect_status(404);
            user.delete(&format!("{path}?version=3"))
                .await?
                .expect_status(404);
        }
        assert_eq!(editor.get(&path).await?.expect_status(200).json()?, meta);
        let sealed = create(&mut editor, "seal").await?;
        let path = format!("/guides/{sealed}/cover/");
        editor
            .upload(&path, 1, &image, "image/png")
            .await?
            .expect_status(204);
        editor.get(&path).await?.expect_status(404);
        assert_eq!(
            reviewer.get(&path).await?.expect_status(200).json()?["version"],
            2
        );
    }

    #[cfg(feature = "html")]
    for prefix in ["/manuals/", "/staff/manuals/"] {
        let owner = create(&mut editor, "seal").await?;
        let path = format!("{prefix}{owner}/files/");
        let saved = super::staff::submit(&mut editor, &path, 1, "source", b"hidden", true)
            .await?
            .expect_status(303);
        assert_eq!(saved.header("location"), Some(prefix));
        let detail = format!("{prefix}{id}/");
        let page = masked.get(&detail).await?.expect_status(200);
        let body = page.text()?.replace("&#x2f;", "/");
        assert!(!body.contains("multipart/form-data") && !body.contains("manual.txt"));
        assert!(!body.contains("/cover/"));
        let list = masked.get(prefix).await?.expect_status(200);
        assert!(!list.text()?.replace("&#x2f;", "/").contains("/cover/"));
        let access = reviewer.get(&detail).await?.expect_status(200);
        assert!(access.text()?.contains("manual.txt"));
    }
    site.close().await
}
