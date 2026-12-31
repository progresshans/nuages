use nuages::prelude::*;
use serde_json::json;
#[derive(Model)]
#[model(name = "print.Layout", table = "print_layout")]
#[schema(fields(id, template))]
struct Layout {
    id: Key<Self>,
    #[column(max_len = 60)]
    template: FilePath,
}
impl Policy for Layout {
    const STAFF_PERMISSIONS: bool = true;
}

#[cfg(all(feature = "i18n", feature = "html"))]
#[test]
fn translation_inventory_describes_both_selectors_without_exporting_filenames() -> Result<()> {
    let files = FileChoices::new(["staff-only.html".parse()?]);
    let form = Form::new().field(
        Input::for_create(Layout::TEMPLATE)
            .help("Choose a layout")
            .file_choices(files.clone()),
    );
    let project = App::new("Print")
        .accounts(Accounts::username())
        .locale(Locale::new("fr", "Français"))
        .form(
            FormView::new(
                "layouts",
                form,
                || json!({"type":"object"}),
                |ctx, _| async move { ctx.json(json!({})) },
            )
            .page("/layout/", "Print"),
        )
        .mount(
            Resource::<Layout>::new()
                .name("print.public")
                .api("/templates/")
                .with_schema(
                    Schema::new().field(
                        Layout::TEMPLATE,
                        FieldOptions::new()
                            .help("Select a layout")
                            .file_choices(files),
                    ),
                ),
        )
        .project(".")?;
    for _ in 0..2 {
        let report = project.translation_report("fr")?;
        for scope in ["layouts", "print.public"] {
            for key in [
                format!("help.{scope}.template"),
                format!("error.{scope}.template.invalid_value"),
            ] {
                assert!(report.iter().any(|row| row.key == key), "{key}");
            }
        }
        assert!(!report.iter().any(|row| row.key.contains("staff-only.html")));
    }
    Ok(())
}

#[tokio::test]
async fn templates_come_from_an_application_owned_snapshot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for name in ["agenda.html", "ticket.html", ".internal", "notes.txt"] {
        std::fs::write(dir.path().join(name), b"not a response")?;
    }
    std::fs::create_dir(dir.path().join("nested.html"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("ticket.html"), dir.path().join("link.html"))?;
    let files = FileChoices::read_dir(dir.path())?.matching(|file| file.ends_with(".html"));
    assert_eq!(
        files
            .paths()
            .iter()
            .map(FilePath::as_str)
            .collect::<Vec<_>>(),
        ["agenda.html", "ticket.html"]
    );
    for invalid in [
        "",
        "/absolute",
        "a/../b",
        "./x",
        "a//b",
        "c:\\folder",
        "a\0b",
    ] {
        assert!(invalid.parse::<FilePath>().is_err());
    }
    let form = Form::new().field(Input::for_create(Layout::TEMPLATE).file_choices(files.clone()));
    assert!(form.encoded(b"template=agenda.html").is_ok());
    assert!(form.json(br#"{"template":"unknown.html"}"#).is_err());
    assert!(!form.schema()?.to_string().contains("ticket.html"));
    let options = FieldOptions::new().file_choices(files);
    let app = App::new("Print")
        .accounts(Accounts::username())
        .model::<Layout>()
        .resource(
            Resource::<Layout>::new()
                .name("print.public")
                .api("/templates/")
                .with_schema(Schema::new().field(Layout::TEMPLATE, options.clone())),
        )
        .admin(|admin| {
            admin.register::<Layout>().field(Layout::TEMPLATE, options);
        })
        .test()
        .await?;
    let mut client = app.staff::<Layout>("printer", &Permission::ALL).await?;
    client
        .post_json("/templates/", json!({"template":"notes.txt"}))
        .await?
        .expect_status(422);
    client
        .post_json("/templates/", json!({"template":"ticket.html"}))
        .await?
        .expect_status(201);
    let row = app.scope(Layout::query().one()).await?;
    assert_eq!(row.template.as_str(), "ticket.html");
    #[cfg(feature = "html")]
    {
        let page = client
            .get("/admin/print/layout/1/change/")
            .await?
            .expect_status(200);
        assert!(page.text()?.contains("value=\"ticket.html\" selected"));
        assert!(!page.text()?.contains("not a response"));
        client
            .post_form(
                "/admin/print/layout/1/change/",
                &[("template", "unknown.html")],
            )
            .await?
            .expect_status(422);
    }
    app.close().await?;
    Ok(())
}
