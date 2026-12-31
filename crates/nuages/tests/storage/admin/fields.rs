use super::*;

projection! {
    #[projection(read)]
    Card for Request { id, title }
}

#[test]
fn sections_must_select_distinct_model_inputs() -> Result<()> {
    let root = tempfile::tempdir()?;
    for invalid in [
        Admin::at("/staff/").fieldset("  ", Request::TITLE),
        Admin::at("/staff/").fieldset("System", Request::ID),
        // A read projection can display an ID. Reusing it on an edit
        // form must still reject the immutable field.
        Admin::at("/staff/")
            .columns::<Card>()
            .change_fields(|f| f.field_order(Card::columns())),
        Admin::at("/staff/")
            .field_order(Request::TITLE)
            .fieldset("More", (Request::ACCEPTED, Request::TITLE)),
        Admin::at("/staff/").read_only().field_order(Request::TITLE),
        Admin::at("/staff/").fieldset("Notes", Request::NOTE),
        Admin::at("/staff/").fields_when(|_, _| false, |f| f.field_order(Request::ID)),
        Admin::at("/staff/")
            .add_fields(|f| f.field_order(Request::TITLE))
            .add_fields(|f| f.fieldset("Repeat", Request::TITLE)),
        Admin::at("/staff/")
            .read_only()
            .change_fields(|f| f.field_order(Request::TITLE)),
    ] {
        let site = App::new("Clinic").accounts(Accounts::username()).mount(
            requests()
                .admin(invalid)
                .with_schema(Schema::new().field(Request::NOTE, FieldOptions::new().read_only())),
        );
        assert!(matches!(site.project(root.path()), Err(Error::Schema(_))));
    }
    for (admin, options) in [
        (
            Admin::at("/staff/").add_fields(|f| f.field_order(Request::NOTE)),
            FieldOptions::new().update_only(),
        ),
        (
            Admin::at("/staff/").change_fields(|f| f.field_order(Request::NOTE)),
            FieldOptions::new().create_only(),
        ),
    ] {
        let resource = requests()
            .admin(admin)
            .with_schema(Schema::new().field(Request::NOTE, options));
        let site = App::new("Clinic")
            .accounts(Accounts::username())
            .mount(resource);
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
                .field_order(Request::TITLE)
                .change_fields(|f| f.fieldset("Pending", (Request::TITLE, Request::NOTE)))
                .fields_when(
                    |actor, row| actor.can("clinic.priority") && row.is_some_and(|r| r.accepted),
                    |f| {
                        f.fieldset("Priority", Request::TITLE)
                            .fieldset("Secret", Request::NOTE)
                    },
                )
                .fields_when(
                    |_, row| row.is_some_and(|r| r.accepted),
                    |f| {
                        f.fieldset("Accepted", Request::TITLE)
                            .fieldset("Internal", Request::NOTE)
                    },
                ),
        );
    let cards = Resource::<Request>::new()
        .name("clinic.cards")
        .read_as::<Card>()
        .api("/api/cards/");
    let app = start(root.path(), App::new("Clinic").mount(site).mount(cards)).await?;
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
    // The writable admin uses a wire alias. The same saved row on the
    // separate read-only mount exposes only the two declared Card fields.
    let expected = Card {
        id: Key::<Request>::new(1)?,
        title: "Visit".into(),
    };
    let card = editor
        .get("/api/cards/1/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(card, json!({"id": expected.id, "title": expected.title}));
    let change = "/office/1/change/";
    let errors = editor
        .post_form(
            change,
            &[
                invalid[0],
                invalid[1],
                ("accepted", "true"),
                ("version", "1"),
            ],
        )
        .await?
        .expect_status(422);
    let html = errors.text()?;
    // Invalid submitted values cannot switch layouts or modify the record.
    assert!(html.contains("<legend>Pending</legend>") && html.contains("href=\"#field-subject\""));
    assert!(!html.contains("<legend>Accepted</legend>") && !html.contains(legend));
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
    assert!(
        html.contains("<legend>Accepted</legend>") && !html.contains("<legend>Pending</legend>")
    );
    assert!(!html.contains("Internal") && !html.contains("name=\"note\""));
    assert!(html.contains("name=\"subject\"") && html.contains("name=\"accepted\""));
    editor
        .post_form(
            change,
            &[("subject", "Visit"), ("note", "blocked"), ("version", "2")],
        )
        .await?
        .expect_status(403);
    let delegate = app.test_user("delegate").await?;
    let auth = app.auth()?;
    auth.provision_staff(delegate.id(), "priority", "clinic.edit")
        .await?;
    auth.set_permission("priority", "clinic.priority", true)
        .await?;
    let mut client = delegate.login().await?;
    let page = client.get(change).await?.expect_status(200);
    let html = page.text()?;
    // Both rules match. Only the first should apply and the note stays hidden.
    assert!(
        html.contains("<legend>Priority</legend>") && !html.contains("<legend>Accepted</legend>")
    );
    assert!(!html.contains("Secret") && !html.contains("name=\"note\""));
    assert_eq!(html.matches("name=\"subject\"").count(), 1);
    assert!(html.contains("name=\"accepted\""));
    assert_eq!(app.audit("clinic.inbox", 1).await?.len(), 2);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn ordinary_intake_uses_text_and_date_controls_without_exposing_values() -> Result<()> {
    #[derive(Model)]
    #[model(name = "service.Repair", table = "service_repair")]
    #[schema(fields(id, title, tag, note, visit, code, masked(write_only), version))]
    struct Repair {
        id: Key<Self>,
        #[column(max_len = 8)]
        title: String,
        tag: Option<String>,
        note: Option<String>,
        visit: Option<Date>,
        code: Option<String>,
        masked: Option<String>,
        version: Revision,
    }
    impl Policy for Repair {
        const STAFF_PERMISSIONS: bool = true;
    }
    let intake = FieldOptions::new().omit_from_response();
    let redisplay = FieldOptions::new().redisplay_input();
    let app = App::new("Repairs")
        .accounts(Accounts::username())
        .mount(
            Resource::<Repair>::new()
                .name("service.repairs")
                .api("/api/repairs/")
                .pages("/repairs/")
                .with_schema(
                    Schema::new()
                        .field(Repair::NOTE, intake)
                        .field(Repair::TAG, redisplay.clone())
                        .field(Repair::VISIT, redisplay.clone())
                        .field(
                            Repair::CODE,
                            FieldOptions::new().write_only().redisplay_input(),
                        )
                        .field(Repair::MASKED, redisplay),
                )
                .admin(
                    Admin::at("/repairs-admin/").fieldset("Schedule", (Repair::TAG, Repair::VISIT)),
                ),
        )
        .test()
        .await?;
    let mut client = app.staff::<Repair>("operator", &Permission::ALL).await?;
    for path in ["/repairs/new/", "/repairs-admin/add/"] {
        let page = client.get(path).await?.expect_status(200);
        let html = page.text()?;
        for (field, kind) in [
            ("tag", "text"),
            ("visit", "date"),
            ("code", "password"),
            ("masked", "password"),
        ] {
            let label = format!(r#"name="{field}""#);
            let input = html
                .split("<input ")
                .filter_map(|s| s.split_once('>'))
                .map(|(s, _)| s)
                .find(|attrs| attrs.contains(&label))
                .unwrap();
            assert!(input.contains(&format!(r#"type="{kind}""#)), "{field}");
        }
    }
    let bad = client
        .post_form(
            "/repairs-admin/add/",
            &[
                ("title", "too long for this field"),
                ("tag", "TAG-09<safe>"),
                ("note", "omitted-note"),
                ("visit", "2032-02-29"),
                ("code", "hidden-one"),
                ("masked", "hidden-two"),
            ],
        )
        .await?
        .expect_status(422);
    let html = bad.text()?;
    assert!(html.contains("too long for this field"));
    assert!(html.contains("TAG-09&lt;safe&gt;") && !html.contains("<safe>"));
    assert!(html.contains(r#"value="2032-02-29""#));
    for omitted in ["omitted-note", "hidden-one", "hidden-two"] {
        assert!(!html.contains(omitted));
    }
    let row=client.post_json("/api/repairs/", serde_json::json!({"title":"Fix","tag":"TAG-09","visit":"2032-02-29","code":"hidden-one","masked":"hidden-two"})).await?.expect_status(201).json()?;
    assert_eq!(row, serde_json::json!({"id":"1","title":"Fix","version":1}));
    let edit = client
        .get("/repairs-admin/1/change/")
        .await?
        .expect_status(200);
    let html = edit.text()?;
    assert!(!html.contains("TAG-09") && !html.contains("2032-02-29"));
    let rejected = client
        .post_form(
            "/repairs/new/",
            &[
                ("title", "still too long"),
                ("tag", "correct-this"),
                ("code", "secret-again"),
                ("masked", "model-hidden"),
            ],
        )
        .await?
        .expect_status(422);
    let html = rejected.text()?;
    assert!(html.contains("correct-this"));
    assert!(!html.contains("secret-again") && !html.contains("model-hidden"));
    app.close().await
}
