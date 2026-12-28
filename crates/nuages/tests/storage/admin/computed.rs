//! Staff-only display cells have no effect on public reads, downloads or writes.
use super::{Request, sign_in, start};
use nuages::{data::measure_queries, prelude::*};
use serde_json::json;

fn queue() -> Admin<Request> {
    Admin::at("/queue/")
        .column(Request::TITLE)
        .column(Request::NOTE)
        .column(Request::ACCEPTED)
        .display(
            "summary",
            "Dispatch",
            (Request::TITLE, Request::NOTE),
            |(title, note)| Some(format!("Check <{title} / {}>", note?)),
        )
        .computed_text(
            "work_card",
            "Desk summary",
            &["headline", "note"],
            |values| {
                // Even another selected admin column is outside this declaration.
                assert_eq!(values.as_object()?.len(), 2);
                let title = values["headline"].as_str()?;
                let note = values["note"].as_str()?;
                Some(format!("Desk <{title}: {note}>"))
            },
        )
}

fn resource(admin: Admin<Request>) -> Resource<Request> {
    Resource::new()
        .name("clinic.queue")
        .with_schema(
            Schema::new()
                .field(Request::TITLE, FieldOptions::new().alias("headline"))
                .computed_text("caption", "Caption", &["headline"], |values| {
                    Some(format!("Public {}", values["headline"].as_str()?))
                }),
        )
        .api("/tickets/")
        .admin(admin)
}

#[test]
fn declaration_requires_distinct_names_and_selected_readable_dependencies() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for invalid in [
        queue().display("hidden_id", "Not selected", Request::ID, |_| None),
        queue().display("caption", "Already used", Request::NOTE, |_| None),
        queue().display(
            "twice",
            "Repeated",
            (Request::TITLE, Request::TITLE),
            |_| None,
        ),
        queue().computed_text("work_card", "Another", &["note"], |_| None),
        queue().computed_text("title", "Logical name", &["note"], |_| None),
        queue().computed_text("headline", "Wire name", &["note"], |_| None),
        queue().computed_text("caption", "API name", &["note"], |_| None),
        queue().computed_text("notes", " ", &["note"], |_| None),
        queue().computed_text("notes", "Repeated", &["note", "note"], |_| None),
        queue().computed_text("notes", "Unselected", &["id"], |_| None),
        queue().computed_text("notes", "Derived", &["work_card"], |_| None),
        queue().computed_text("notes", "Alias required", &["title"], |_| None),
    ] {
        assert!(matches!(
            App::new("Clinic")
                .accounts(Accounts::username())
                .mount(resource(invalid))
                .project(dir.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn list_and_detail_share_authorized_escaped_cells_without_row_queries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let clinic = App::new("Clinic").mount(resource(queue()).admin_page(
        "download",
        "Download",
        |view| async move {
            let data = view.objects().page(1).await?;
            Response::json_attachment("queue.json", data)
        },
    ));
    #[cfg(feature = "i18n")]
    let clinic =
        clinic.locale(Locale::new("fr", "Français").message("field.work_card", "Résumé <interne>"));
    let app = start(dir.path(), clinic).await?;
    let mut editor = sign_in(&app, "editor", true).await?;
    let mut observer = sign_in(&app, "observer", false).await?;
    let first = editor
        .post_json("/tickets/", json!({"headline":"One","note":"receipt"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(first["caption"], "Public One");
    assert!(first.get("work_card").is_none() && first.get("summary").is_none());
    let (one, base) = measure_queries(editor.get("/queue/")).await;
    assert!(
        one?.expect_status(200)
            .text()?
            .contains("Desk &lt;One: receipt&gt;")
    );
    for item in [
        json!({"headline":"Two","note":"sealed","accepted":true}),
        json!({"headline":"Three","note":null}),
        json!({"headline":"Four","note":"incoming"}),
    ] {
        editor
            .post_json("/tickets/", item)
            .await?
            .expect_status(201);
    }
    let (list, full) = measure_queries(editor.get("/queue/")).await;
    let page = list?.expect_status(200);
    let html = page.text()?;
    assert!(html.contains("Desk summary") && html.contains("Desk &lt;Four: incoming&gt;"));
    assert_eq!(html.matches("Desk &lt;").count(), 2);
    assert_eq!(html.matches("Check &lt;").count(), 2);
    assert!(html.contains("Dispatch") && html.contains("Check &lt;Four"));
    assert!(!html.contains("sealed") && !html.contains("Public One"));
    // A clock tick may add a session UPDATE. Compare result-producing SQL.
    assert!(base.fetches > 0 && full.rows_returned > base.rows_returned);
    assert_eq!(base.fetches, full.fetches);
    println!("admin computed cells (1 vs 4 records) {base:?} {full:?}");

    let detail = editor.get("/queue/1/").await?.expect_status(200);
    assert!(
        detail.text()?.contains("Desk summary")
            && detail.text()?.contains("Desk &lt;One: receipt&gt;")
    );
    for path in ["/queue/2/", "/queue/3/"] {
        let detail = editor.get(path).await?.expect_status(200);
        assert!(!detail.text()?.contains("Dispatch"));
        assert!(!detail.text()?.contains("Desk summary") && !detail.text()?.contains("sealed"));
    }
    for path in ["/queue/", "/queue/1/"] {
        let page = observer.get(path).await?.expect_status(200);
        assert!(!page.text()?.contains("Dispatch"));
        assert!(!page.text()?.contains("Desk summary") && !page.text()?.contains("receipt"));
        #[cfg(feature = "i18n")]
        {
            let translated = editor
                .get(&format!("{path}?lang=fr"))
                .await?
                .expect_status(200);
            assert!(translated.text()?.contains("Résumé &lt;interne&gt;"));
        }
    }
    for path in [
        "/tickets/",
        "/tickets/1/",
        "/queue/pages/download/",
        "/openapi.json",
    ] {
        let response = editor.get(path).await?.expect_status(200);
        assert!(!response.text()?.contains("work_card"));
    }
    editor
        .post_form(
            "/queue/1/change/",
            &[("version", "1"), ("work_card", "override")],
        )
        .await?
        .expect_status(403);
    editor
        .patch_json("/tickets/1/", json!({"version":1,"work_card":"override"}))
        .await?
        .expect_status(403);
    assert_eq!(editor.get("/tickets/1/").await?.json()?["version"], 1);
    assert_eq!(app.audit("clinic.queue", 1).await?.len(), 1);
    app.close().await;
    Ok(())
}
