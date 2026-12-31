//! Staff configuration joins its exact mount before route generation.
use super::{Request, sign_in, start};
use nuages::prelude::*;
use serde_json::json;

const INBOX: ResourceHandle<Request> = ResourceHandle::new("clinic.inbox");

fn staff(admin: &mut AdminSite) {
    admin
        .resource(INBOX)
        .list(|r| (r.title, r.note))
        .search(|r| r.title)
        .order_by(|r| r.title.asc())
        .page_size(1)
        .history_with_names()
        .page("report", "Report", |_, rows| {
            Response::json_attachment("report.json", rows)
        });
}

#[tokio::test]
async fn mounted_editor_keeps_policy_audit_and_separate_list_defaults() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = start(
        root.path(),
        App::new("Clinic")
            .admin(staff)
            .mount(
                INBOX
                    .builder()
                    .default_api()
                    .order_by(|r| r.title.desc())
                    .page_size(2),
            )
            .admin_site("/staff/"),
    )
    .await?;
    let mut reader = sign_in(&app, "viewer", false).await?;
    let mut writer = sign_in(&app, "editor", true).await?;
    for title in ["Alpha", "Omega"] {
        writer
            .post_json("/api/inbox/", json!({"title":title,"note":"hidden memo"}))
            .await?
            .expect_status(201);
    }
    app.client().get("/staff/inbox/").await?.expect_status(401);
    let rows = reader.get("/staff/inbox/").await?.expect_status(200);
    assert!(rows.text()?.contains("Alpha"));
    assert!(!rows.text()?.contains("Omega"));
    assert!(!rows.text()?.contains("hidden memo"));
    let rows = reader
        .get("/staff/inbox/?q=Omega")
        .await?
        .expect_status(200);
    assert!(rows.text()?.contains("Omega"));
    let report = reader
        .get("/staff/inbox/pages/report/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(report["items"], json!([{"title":"Alpha"}]));
    assert_eq!(report["has_next"], true);
    let api = reader.get("/api/inbox/").await?.expect_status(200).json()?;
    assert_eq!(api["items"][0]["title"], "Omega");
    assert_eq!(api["items"][1]["title"], "Alpha");
    reader.get("/api/inbox/?q=Omega").await?.expect_status(400);
    let edit = "/staff/inbox/1/change/";
    let data = &[("version", "1"), ("title", "Revised")];
    reader.post_form(edit, data).await?.expect_status(403);
    writer.post_form(edit, data).await?.expect_status(303);
    let key = Key::<Request>::new(1)?;
    let events = app.audit_key::<Request>("clinic.inbox", key).await?;
    assert_eq!(
        events.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
        ["create", "edit"]
    );
    assert!(matches!(
        app.scope(Request::get(key)).await,
        Err(Error::Forbidden)
    ));
    app.close().await;
    Ok(())
}

#[test]
fn a_binding_cannot_change_model_policy_or_silently_replace_an_editor() -> Result<()> {
    #[derive(Model)]
    #[model(name = "clinic.Another", table = "clinic_another")]
    #[schema(fields(id, title))]
    struct Another {
        id: Key<Self>,
        title: String,
    }
    struct Different;
    impl Policy for Another {}
    impl Policy<Different> for Another {}
    let root = tempfile::tempdir()?;
    let base = || App::new("Clinic").accounts(Accounts::username());
    let mount = || base().mount(INBOX.builder().default_api());
    mount().admin(staff).project(root.path())?;
    for declaration in [
        base().admin(staff),
        mount().admin(staff).admin(staff),
        base().mount(INBOX.builder().default_admin()).admin(staff),
        mount().admin(|admin| {
            admin.resource(ResourceHandle::<Another>::new("clinic.inbox"));
        }),
        base()
            .mount(
                Resource::<Another>::new()
                    .name("clinic.inbox")
                    .default_api(),
            )
            .admin(|admin| {
                admin.resource(ResourceHandle::<Another, Different>::new("clinic.inbox"));
            }),
        mount().admin(|admin| {
            admin.resource(INBOX).page_size(0);
        }),
        mount().admin(|admin| {
            admin.resource(INBOX).list(|r| r.title).order_by(|r| r.note);
        }),
    ] {
        assert!(matches!(
            declaration.project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn standalone_editors_inherit_late_directories() -> Result<()> {
    #[derive(Model)]
    #[model(name = "clinic.Room", table = "clinic_room")]
    struct Room {
        id: Key<Self>,
        title: String,
    }
    let root = tempfile::tempdir()?;
    let app = start(
        root.path(),
        App::new("Clinic")
            .admin(|admin| {
                admin.register::<Room>();
            })
            .admin_site("/workspace/"),
    )
    .await?;
    let mut staff = app
        .test_staff::<Room>("viewer", &[Permission::View])
        .await?
        .login()
        .await?;
    staff
        .get("/workspace/clinic/room/")
        .await?
        .expect_status(200);
    staff.get("/admin/clinic/room/").await?.expect_status(404);
    staff.get("/api/Room/").await?.expect_status(404);
    app.close().await;
    Ok(())
}
