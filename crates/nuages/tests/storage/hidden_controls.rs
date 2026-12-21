//! An edit cannot use the contents of a field the user is not allowed to see.
use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name="desk.Settings",table="hidden_settings",audit=Required)]
#[schema(fields(
    id,
    title,
    listed,
    confirmed(write_only),
    internal,
    reviewed(write_only),
    number(write_only),
    pin(write_only),
    version
))]
struct Settings {
    id: Key<Self>,
    title: String,
    #[column(default = true)]
    listed: bool,
    #[column(default = true)]
    confirmed: bool,
    internal: bool,
    reviewed: Option<bool>,
    #[column(default = 5361813920849217)]
    number: i64,
    #[column(default = "private-default")]
    pin: String,
    version: Revision,
}
impl Policy for Settings {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn can_admin(a: &Actor) -> bool {
        a.is_staff()
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
    fn restrict(&self, _: Option<&Actor>, access: &mut FieldAccess<Self>) {
        if self.title == "Locked" {
            access.deny_update(Self::CONFIRMED);
        }
    }
}

fn controls() -> Schema<Settings> {
    Schema::new().field(
        Settings::INTERNAL,
        FieldOptions::new().alias("restricted").write_only(),
    )
}

fn selector<'a>(html: &'a str, name: &str) -> &'a str {
    html.split("<select ")
        .skip(1)
        .filter_map(|s| s.split_once("</select>"))
        .map(|(body, _)| body)
        .find(|s| s.contains(&format!(r#"name="{name}""#)))
        .unwrap()
}

fn check_keep(html: &str) {
    for name in ["confirmed", "restricted", "reviewed"] {
        let select = selector(html, name);
        assert!(!select.contains(" required"));
        assert!(select.contains("Keep current value"));
        assert!(
            !select.contains("value=\"1\" selected") && !select.contains("value=\"0\" selected")
        );
    }
    for secret in [
        "private-default",
        "stored-pin",
        "submitted-pin",
        "5361813920849217",
        "9852174136594201",
    ] {
        assert!(!html.contains(secret));
    }
}

#[tokio::test]
async fn editing_visible_fields_preserves_write_only_controls_until_explicitly_changed()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let settings = Resource::<Settings>::new()
        .name("settings")
        .api("/api/settings/")
        .pages("/settings/")
        .admin(Admin::at("/staff/"))
        .with_schema(controls())
        .on_update(|view| view.save());
    let required = Resource::<Settings>::new()
        .name("confirm")
        .pages("/confirm/")
        .api("/api/confirm/")
        .with_schema(
            controls()
                .field(
                    Settings::CONFIRMED,
                    FieldOptions::new().required_on_update(),
                )
                .field(Settings::REVIEWED, FieldOptions::new().required_on_update()),
        );
    let project = App::new("Settings")
        .accounts(Accounts::username())
        .mount(settings)
        .mount(required)
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let site = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = site.auth()?.create_user("admin", &password).await?;
    site.auth()?.set_staff(actor.id, true).await?;
    let mut client = site.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"admin","password":password}),
        )
        .await?
        .expect_status(200);
    let data = json!({
        "title":"Original","listed":true,"confirmed":true,"restricted":true,
        "reviewed":true,"number":"9852174136594201","pin":"stored-pin"
    });
    let created = client
        .post_json("/api/settings/", data)
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(
        created,
        json!({"id":"1","title":"Original","listed":true,"version":1})
    );
    let edit = "/settings/1/edit/";
    let admin = "/staff/1/change/";
    // Only the readable, unchecked checkbox should become false.
    client
        .post_form(edit, &[("title", "Renamed"), ("version", "1")])
        .await?
        .expect_status(303);
    assert_eq!(
        site.audit("settings", 1).await?[1].fields,
        ["title", "listed"]
    );
    for path in [edit, admin] {
        let page = client
            .get(&format!("{path}?lang=en"))
            .await?
            .expect_status(200);
        check_keep(page.text()?);
    }
    let invalid = client
        .post_form(
            admin,
            &[
                ("title", ""),
                ("confirmed", "0"),
                ("pin", "submitted-pin"),
                ("version", "2"),
            ],
        )
        .await?
        .expect_status(422);
    check_keep(invalid.text()?);
    client
        .post_form(
            admin,
            &[
                ("title", "Another"),
                ("confirmed", ""),
                ("restricted", ""),
                ("reviewed", ""),
                ("number", ""),
                ("pin", ""),
                ("version", "2"),
            ],
        )
        .await?
        .expect_status(303);
    assert_eq!(site.audit("settings", 1).await?[2].fields, ["title"]);
    client
        .post_form(
            edit,
            &[
                ("title", "Another"),
                ("confirmed", "0"),
                ("restricted", "0"),
                ("reviewed", "0"),
                ("number", "0"),
                ("pin", "new-pin"),
                ("version", "3"),
            ],
        )
        .await?
        .expect_status(303);
    assert_eq!(
        site.audit("settings", 1).await?[3].fields,
        ["confirmed", "internal", "reviewed", "number", "pin"]
    );
    let confirm = "/confirm/1/edit/";
    let required = client.get(confirm).await?.expect_status(200);
    for name in ["confirmed", "reviewed"] {
        let select = selector(required.text()?, name);
        assert!(select.contains(" required"));
        assert!(!select.contains("Keep current value"));
    }
    for fields in [
        &[("title", "Missing"), ("version", "4")][..],
        &[
            ("title", "Blank"),
            ("confirmed", ""),
            ("reviewed", ""),
            ("version", "4"),
        ],
    ] {
        client.post_form(confirm, fields).await?.expect_status(422);
    }
    client
        .post_form(
            confirm,
            &[
                ("title", "Locked"),
                ("confirmed", "1"),
                ("reviewed", "1"),
                ("version", "4"),
            ],
        )
        .await?
        .expect_status(303);
    assert_eq!(
        site.audit("confirm", 1).await?[0].fields,
        ["title", "confirmed", "reviewed"]
    );
    client
        .post_form(
            edit,
            &[("title", "Rejected"), ("confirmed", ""), ("version", "5")],
        )
        .await?
        .expect_status(403);
    let current = client
        .get("/api/settings/1/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        current,
        json!({"id":"1","title":"Locked","listed":false,"version":5})
    );
    // JSON still distinguishes invalid empty strings from explicit NULL.
    client
        .patch_json("/api/settings/1/", json!({"version":5,"restricted":""}))
        .await?
        .expect_status(422);
    client
        .patch_json("/api/settings/1/", json!({"version":5,"reviewed":null}))
        .await?
        .expect_status(200);
    assert_eq!(site.audit("settings", 1).await?[4].fields, ["reviewed"]);
    site.close().await;
    Ok(())
}
