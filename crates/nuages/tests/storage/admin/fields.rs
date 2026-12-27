use super::*;

#[test]
fn sections_must_select_distinct_model_inputs() -> Result<()> {
    let root = tempfile::tempdir()?;
    for invalid in [
        Admin::at("/staff/").fieldset("  ", Request::TITLE),
        Admin::at("/staff/").fieldset("System", Request::ID),
        Admin::at("/staff/")
            .field_order(Request::TITLE)
            .fieldset("More", (Request::ACCEPTED, Request::TITLE)),
        Admin::at("/staff/").read_only().field_order(Request::TITLE),
        Admin::at("/staff/").fieldset("Notes", Request::NOTE),
    ] {
        let site = App::new("Clinic").accounts(Accounts::username()).mount(
            requests()
                .admin(invalid)
                .with_schema(Schema::new().field(Request::NOTE, FieldOptions::new().read_only())),
        );
        assert!(matches!(site.project(root.path()), Err(Error::Schema(_))));
    }
    Ok(())
}

#[tokio::test]
async fn visible_controls_keep_aliases_errors_and_privacy_on_add_and_change() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = requests()
        .with_schema(
            Schema::new()
                .field(Request::NOTE, FieldOptions::new().write_only())
                .field(
                    Request::TITLE,
                    FieldOptions::new().alias("subject").max_len(8),
                ),
        )
        .admin(
            Admin::at("/office/")
                .fieldset("Internal <notes>", Request::NOTE)
                .field_order(Request::TITLE),
        );
    let app = start(root.path(), App::new("Clinic").mount(site)).await?;
    let mut editor = sign_in(&app, "editor", true).await?;
    let add = "/office/add/";
    let initial = editor.get(add).await?.expect_status(200);
    let html = initial.text()?;
    let legend = "<legend>Internal &lt;notes&gt;</legend>";
    let note = html.find("name=\"note\"").unwrap();
    let subject = html.find("name=\"subject\"").unwrap();
    let accepted = html.find("name=\"accepted\"").unwrap();
    assert!(html.find(legend).unwrap() < note && note < subject && subject < accepted);
    assert_eq!(html.matches("name=\"note\"").count(), 1);
    assert!(html.contains("for=\"field-note\"") && html.contains("id=\"field-note\""));

    let invalid = [
        ("subject", "Too many letters"),
        ("note", "not for redisplay"),
    ];
    let errors = editor.post_form(add, &invalid).await?.expect_status(422);
    let html = errors.text()?;
    assert!(html.contains(legend) && !html.contains("not for redisplay"));
    assert!(html.contains("href=\"#field-subject\""));
    assert!(html.contains("aria-invalid=\"true\""));
    assert!(html.contains("aria-describedby=\"field-subject-info\""));
    assert!(html.contains("id=\"field-subject-info\""));
    assert!(html.contains("value=\"Too many letters\""));

    editor
        .post_form(add, &[("subject", "Visit"), ("note", "original secret")])
        .await?
        .expect_status(303);
    let change = "/office/1/change/";
    let errors = editor
        .post_form(change, &[invalid[0], invalid[1], ("version", "1")])
        .await?
        .expect_status(422);
    let html = errors.text()?;
    assert!(html.contains(legend) && html.contains("href=\"#field-subject\""));
    assert!(!html.contains("original secret") && !html.contains("not for redisplay"));
    assert_eq!(app.audit("clinic.inbox", 1).await?.len(), 1);
    let saved = editor
        .patch_json("/api/requests/1/", json!({"version":1,"accepted":true}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(saved["subject"], "Visit");
    assert!(saved.get("note").is_none());
    let page = editor.get(change).await?.expect_status(200);
    let html = page.text()?;
    assert!(!html.contains("Internal") && !html.contains("name=\"note\""));
    assert!(html.contains("name=\"subject\"") && html.contains("name=\"accepted\""));
    editor
        .post_form(
            change,
            &[("subject", "Visit"), ("note", "blocked"), ("version", "2")],
        )
        .await?
        .expect_status(403);
    assert_eq!(app.audit("clinic.inbox", 1).await?.len(), 2);
    app.close().await;
    Ok(())
}
