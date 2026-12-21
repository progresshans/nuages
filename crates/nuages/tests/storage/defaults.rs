//! A caller can choose omission, an explicit value or (on optional fields)
//! NULL. Only omission on creation uses the database default.
use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name = "publishing.Draft", table = "literal_draft")]
#[schema(fields(
    id,
    title,
    counter,
    note,
    amount,
    marker,
    hidden,
    pin(write_only),
    version
))]
struct Draft {
    id: Key<Self>,
    #[column(default = "A&B\n한글")]
    title: String,
    #[column(default = 9007199254740993)]
    counter: i64,
    #[column(default = "")]
    note: Option<String>,
    #[column(default = -42)]
    amount: Option<i64>,
    #[column(default = "")]
    marker: String,
    #[column(default = "policy-internal")]
    hidden: String,
    #[column(default = "write-internal")]
    pin: Option<String>,
    #[column(private, default = "storage-internal")]
    internal: String,
    version: Revision,
}

impl Policy for Draft {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        fields.hide(Self::HIDDEN);
        fields
    }
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
}

#[tokio::test]
async fn declared_defaults_match_create_only_openapi_and_form_initials() -> Result<()> {
    let root = tempfile::tempdir()?;
    let drafts = Resource::<Draft>::new().api("/api/drafts/");
    #[cfg(feature = "html")]
    let drafts = drafts.pages("/drafts/");
    let project = App::new("Publishing")
        .accounts(Accounts::username())
        .mount(drafts)
        .project(root.path())?;
    let spec = project.describe();
    assert!(!spec.to_string().contains("-internal"));
    let input = &spec["paths"]["/api/drafts/"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert!(input.get("required").is_none());
    let props = &input["properties"];
    assert_eq!(props["counter"]["default"], "9007199254740993");
    assert_eq!(props["amount"]["default"], "-42");
    assert_eq!(props["note"]["default"], "");
    assert_eq!(props["marker"]["minLength"], 1);
    assert_eq!(props["marker"]["x-insert-default"], "");
    let patch = &spec["paths"]["/api/drafts/{id}/"]["patch"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert!(patch["properties"]["counter"].get("default").is_none());

    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("draft_author", &password).await?;
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"draft_author","password":password}),
        )
        .await?
        .expect_status(200);
    let row = client
        .post_json("/api/drafts/", json!({}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(row["title"], "A&B\n한글");
    assert_eq!(row["counter"], "9007199254740993");
    assert_eq!(row["amount"], "-42");
    assert_eq!(row["note"], "");
    assert_eq!(row["marker"], "");
    assert!(!row.to_string().contains("-internal"));
    let item = format!("/api/drafts/{}/", row["id"].as_str().unwrap());
    let updated = client
        .patch_json(
            &item,
            json!({"version":1,"amount":null,"note":null,"counter":"0"}),
        )
        .await?
        .expect_status(200)
        .json()?;
    assert!(updated["amount"].is_null() && updated["note"].is_null());
    assert_eq!(updated["counter"], "0");
    let updated = client
        .patch_json(&item, json!({"version":2,"note":""}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(updated["note"], "");
    assert!(updated["amount"].is_null());
    assert_eq!(updated["counter"], "0");
    for bad in [
        json!({"counter":null}),
        json!({"title":""}),
        json!({"marker":""}),
    ] {
        client
            .post_json("/api/drafts/", bad)
            .await?
            .expect_status(422);
    }

    #[cfg(feature = "html")]
    {
        let form = client.get("/drafts/new/").await?.expect_status(200);
        let body = form.text()?;
        assert!(body.contains("A&amp;B\n한글"));
        assert!(body.contains(r#"value="9007199254740993""#));
        assert!(body.contains(r#"value="-42""#));
        assert!(!body.contains("-internal"));
        let rejected = client
            .post_form("/drafts/new/", &[("title", "")])
            .await?
            .expect_status(422);
        assert!(rejected.text()?.contains("9007199254740993"));
        let created = client
            .post_form(
                "/drafts/new/",
                &[
                    ("title", "A&B\r\n한글"),
                    ("counter", "9007199254740993"),
                    ("amount", ""),
                    ("note", ""),
                    ("note:blank", "empty"),
                    ("marker", "set"),
                    ("pin", ""),
                ],
            )
            .await?
            .expect_status(303);
        let detail = created.header("location").unwrap();
        let saved = client
            .get(&format!("/api{detail}"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(saved["title"], "A&B\n한글");
        assert!(saved["amount"].is_null());
        assert_eq!(saved["note"], "");
        assert_eq!(saved["marker"], "set");
    }
    app.close().await;
    Ok(())
}
