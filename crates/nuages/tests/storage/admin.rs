//! A staff-only surface that shares policies with the public service.
mod actions;
mod bindings;
mod computed;
mod editorial;
mod fields;
mod functions;
mod pages;
mod preview;
mod ranking;
mod staff;
mod standalone;
const ACCEPT: Action = Action::named("clinic.accept");
const REOPEN: Action = Action::named("clinic.reopen");
use nuages::{Client, prelude::*};
use serde_json::json;

#[derive(Model)]
#[model(name="clinic.Request",table="clinic_request",audit=Required)]
#[schema(fields(id, title, note, accepted, version))]
struct Request {
    id: Key<Self>,
    title: String,
    note: Option<String>,
    #[column(default = false)]
    accepted: bool,
    version: Revision,
}
impl Policy for Request {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(Actor::is_staff) {
            Filter::all()
        } else {
            Filter::none()
        }
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut mask = FieldAccess::schema();
        if !actor.is_some_and(Self::can_manage) {
            mask.hide(Self::NOTE);
        }
        mask
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, fields| {
        if row.accepted {
            fields.hide(Self::NOTE);
        }
    });
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
    fn can_view_history(&self, _: &Actor) -> bool {
        self.title != "Sealed"
    }
    fn can_manage(actor: &Actor) -> bool {
        actor.can("clinic.edit")
    }
    fn can_create(actor: &Actor) -> bool {
        Self::can_manage(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        Self::can_manage(actor)
            && match action {
                Action::Edit => true,
                ACCEPT => !self.accepted,
                REOPEN => self.accepted,
                _ => false,
            }
    }
}

fn requests() -> Resource<Request> {
    Resource::new()
        .name("clinic.inbox")
        .api("/api/requests/")
        .admin(
            Admin::at("/office/")
                .history()
                .column(Request::TITLE)
                .column(Request::NOTE),
        )
}
async fn start(dir: &std::path::Path, app: App) -> Result<Application> {
    let project = app.accounts(Accounts::username()).project(dir)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    project.start().await
}
async fn sign_in(app: &Application, name: &str, edit: bool) -> Result<Client> {
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = app.auth()?.create_user(name, &password).await?;
    if edit {
        app.auth()?
            .provision_staff(actor.id, "office", "clinic.edit")
            .await?;
    } else {
        app.auth()?.set_staff(actor.id, true).await?;
    }
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":name,"password":password}),
    )
    .await?
    .expect_status(200);
    Ok(c)
}

#[tokio::test]
async fn read_pages_do_not_grant_edits_or_expose_unselected_columns() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let directory = Resource::<Request>::new()
        .name("clinic.directory")
        .read_only()
        .admin(
            Admin::at("/directory/")
                .column(Request::TITLE)
                .detail_template("desk/card.html"),
        );
    let other = Resource::<Request>::new()
        .name("clinic.copy")
        .api("/copy/")
        .admin(
            Admin::at("/copy-office/")
                .read_only()
                .list_template("desk/digest.html"),
        );
    let app = start(
        dir.path(),
        App::new("Clinic")
            .template_in(
                "desk",
                "card.html",
                "{{ fields|length }}:{{ fields[0].value }}{{ record.note }}",
            )
            .template_in(
                "desk",
                "digest.html",
                "{{ records|length }} {{ records[0].links.edit }}",
            )
            .mount(requests())
            .mount(directory)
            .mount(other)
            .admin_site("/admin/"),
    )
    .await?;
    let mut editor = sign_in(&app, "editor", true).await?;
    let mut visitor = sign_in(&app, "observer", false).await?;
    app.client().get("/admin/").await?.expect_status(401);
    for (client, can_add) in [(&mut editor, true), (&mut visitor, false)] {
        let reply = client.get("/admin/").await?.expect_status(200);
        let menu = reply.text()?.replace("&#x2f;", "/");
        assert!(
            menu.contains("/office/")
                && menu.contains("/directory/")
                && menu.contains("/copy-office/")
        );
        assert_eq!(menu.contains("/office/add/"), can_add);
        assert!(!menu.contains("/directory/add/") && !menu.contains("/copy-office/add/"));
        assert!(
            client
                .get("/directory/")
                .await?
                .text()?
                .replace("&#x2f;", "/")
                .contains("/admin/")
        );
    }
    app.client().get("/office/1/").await?.expect_status(401);
    editor
        .post_json(
            "/api/requests/",
            json!({"title":"Visit <today>","note":"confidential"}),
        )
        .await?
        .expect_status(201);
    assert!(
        editor
            .get("/office/1/")
            .await?
            .text()?
            .contains("confidential")
    );
    for path in ["/office/", "/office/1/"] {
        let page = visitor.get(path).await?.expect_status(200);
        let html = page.text()?.replace("&#x2f;", "/");
        if path == "/office/" {
            assert!(html.contains("/office/1/"));
        }
        assert!(html.contains("Visit &lt;today&gt;"));
        for forbidden in ["confidential", "/change/", "/add/"] {
            assert!(!html.contains(forbidden), "{forbidden}");
        }
    }
    for path in ["/office/add/", "/office/1/change/"] {
        visitor.get(path).await?.expect_status(403);
        visitor
            .post_form(path, &[("title", "blocked"), ("version", "1")])
            .await?
            .expect_status(403);
    }
    visitor
        .patch_json("/api/requests/1/", json!({"title":"blocked","version":1}))
        .await?
        .expect_status(403);
    assert_eq!(
        editor
            .get("/directory/1/")
            .await?
            .expect_status(200)
            .text()?,
        "1:Visit &lt;today&gt;"
    );
    assert_eq!(
        editor
            .get("/copy-office/")
            .await?
            .expect_status(200)
            .text()?
            .trim(),
        "1"
    );
    for base in ["/directory/", "/copy-office/"] {
        editor
            .post_form(
                &format!("{base}1/change/"),
                &[("version", "1"), ("title", "blocked")],
            )
            .await?
            .expect_status(404);
        editor
            .post_form(&format!("{base}add/"), &[("title", "blocked")])
            .await?
            .expect_status(405);
    }
    editor
        .post_form("/office/1/change/", &[("version", "1"), ("title", "Done")])
        .await?
        .expect_status(303);
    assert_eq!(editor.get("/copy/1/").await?.json()?["version"], 2);
    assert_eq!(app.audit("clinic.inbox", 1).await?.len(), 2);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn history_is_currently_authorized_and_uses_only_visible_change_names() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = start(
        root.path(),
        App::new("Clinic").mount(requests().page_size(1)),
    )
    .await?;
    let mut editor = sign_in(&app, "editor", true).await?;
    let mut visitor = sign_in(&app, "observer", false).await?;
    let created = editor
        .post_json(
            "/api/requests/",
            json!({"title":"Booking","note":"do-not-echo"}),
        )
        .await?
        .expect_status(201);
    let changed = editor
        .patch_json(
            "/api/requests/1/",
            json!({"note":"private prior value","version":1}),
        )
        .await?
        .expect_status(200);
    let history = "/office/1/history/";
    assert!(
        visitor
            .get("/office/1/")
            .await?
            .text()?
            .replace("&#x2f;", "/")
            .contains(history)
    );
    let page = visitor.get(history).await?.expect_status(200);
    let text = page.text()?;
    assert!(text.replace("&#x2f;", "/").contains(r#"href="/office/1/""#));
    assert!(text.contains(changed.header("x-request-id").unwrap()));
    assert!(!text.contains(created.header("x-request-id").unwrap()));
    assert!(!text.contains(">note<"));
    assert!(text.contains("page=2"));
    let old = editor
        .get(&format!("{history}?page=2"))
        .await?
        .expect_status(200);
    assert!(
        old.text()?
            .contains(created.header("x-request-id").unwrap())
    );
    assert!(old.text()?.contains("note") && !old.text()?.contains("do-not-echo"));
    editor
        .patch_json("/api/requests/1/", json!({"title":"Sealed","version":2}))
        .await?
        .expect_status(200);
    visitor.get(history).await?.expect_status(403);
    assert!(
        !visitor
            .get("/office/1/")
            .await?
            .text()?
            .replace("&#x2f;", "/")
            .contains(history)
    );
    app.close().await;
    Ok(())
}
