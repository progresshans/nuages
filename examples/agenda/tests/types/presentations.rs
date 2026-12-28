//! A planner prepares two submissions, a concurrent correction makes
//! the saved draft stale, and a viewer follows the final decisions.
use nuages::{Application, Client, Result, data::measure_queries};
use serde_json::{Value, json};

const API: &str = "/api/presentations/";
const REVIEW: &str = "/admin/presentations/pages/review/";
const CHOOSER: &str = "/admin/presentations/add/?pick=event";
const LIST_EDIT: &str = "/admin/events/edit-list/";
const PENDING: &str = "/admin/events/pages/pending/";

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":name,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

async fn event(c: &mut Client, title: &str, room: &str) -> Result<String> {
    let row = c
        .post_json(
            "/api/events/",
            json!({
                "title":title,"room":room,"seats":"30","track":"meet","note":"editor-only"
            }),
        )
        .await?
        .expect_status(201)
        .json()?;
    Ok(row["id"].as_str().unwrap().to_owned())
}

async fn schedule(editor: &mut Client, viewer: &mut Client) -> Result<String> {
    for (user, editable) in [(&mut *viewer, false), (&mut *editor, true)] {
        let home = user.get("/admin/").await?.expect_status(200);
        let html = home.text()?.replace("&#x2f;", "/");
        assert!(html.contains(REVIEW) && html.contains(PENDING));
        assert_eq!(html.contains("/admin/reservations/"), editable);
        let screen = user.get(REVIEW).await?.expect_status(200);
        let html = screen.text()?.replace("&#x2f;", "/");
        assert!(html.contains("발표 심사"));
        assert_eq!(html.contains(CHOOSER), editable);
        assert_eq!(html.contains("조회 전용 계정"), !editable);
    }
    viewer.get(CHOOSER).await?.expect_status(403);
    let main = event(editor, "Dawn rehearsal", "Cedar room").await?;
    let other = event(editor, "Cedar summit", "Ballroom").await?;
    let page = viewer
        .get("/admin/events/?q=Cedar&approved=null&seats=30&track=meet&sort=-title")
        .await?
        .expect_status(200);
    let html = page.text()?;
    assert!(
        html.contains("발표 신청")
            && html
                .replace("&#x2f;", "/")
                .contains("/admin/presentations/")
    );
    assert!(html.find("Dawn rehearsal").unwrap() < html.find("Cedar summit").unwrap());
    assert!(!html.contains("editor-only"));
    let empty = viewer
        .get("/admin/events/?q=Cedar&seats=31")
        .await?
        .expect_status(200);
    assert!(!empty.text()?.contains("Dawn rehearsal"));
    let download = viewer.get(PENDING).await?.expect_status(200);
    assert_eq!(
        download.header("content-disposition"),
        Some("attachment; filename=\"pending-events.json\"")
    );
    let page = download.json()?;
    let rows = page["items"].as_array().unwrap();
    assert!(rows.iter().any(|row| row["title"] == "Dawn rehearsal"));
    assert!(
        rows.iter()
            .all(|row| row.get("approved") == Some(&Value::Null) && row.get("note").is_none())
    );
    let detail = format!("/api/events/{main}/");
    let row = viewer.get(&detail).await?.expect_status(200).json()?;
    assert!(row.get("note").is_none());
    viewer
        .patch_json(&detail, json!({"version":1,"approved":true}))
        .await?
        .expect_status(403);
    viewer.get(LIST_EDIT).await?.expect_status(403);

    // A browser sends both titles. The unchecked event stays at revision 1.
    let selected = format!("{other}:1");
    let rename = [
        ("selected", selected.as_str()),
        (&format!("row:{other}:title"), "Cedar panel"),
        (&format!("row:{main}:title"), "Ignored"),
    ];
    viewer
        .post_form(LIST_EDIT, &rename)
        .await?
        .expect_status(403);
    editor.get(LIST_EDIT).await?.expect_status(200);
    editor
        .post_form(LIST_EDIT, &rename)
        .await?
        .expect_status(303);
    assert_eq!(viewer.get(&detail).await?.json()?, row);

    // The stand-alone form finds the newly named event through its picker.
    let add = "/admin/presentations/add/";
    let choices = editor
        .get(&format!("{CHOOSER}&q=Cedar"))
        .await?
        .expect_status(200);
    assert!(choices.text()?.contains("Cedar panel"));
    assert!(!choices.text()?.contains("Dawn rehearsal"));
    let mut data = [
        ("event", "9999999"),
        ("title", "Lighting"),
        ("speaker", "Jo"),
    ];
    let invalid = editor.post_form(add, &data).await?.expect_status(422);
    assert!(
        invalid.text()?.contains("Lighting")
            && invalid.text()?.contains("선택한 항목을 사용할 수 없습니다")
    );
    assert!(!invalid.text()?.contains("9999999"));
    data[0].1 = &other;
    editor.post_form(add, &data).await?.expect_status(303);
    let made = editor.get("/api/presentations/?q=Lighting").await?.json()?;
    assert_eq!(made["items"][0]["event"], other);
    Ok(main)
}

async fn inline(
    app: &Application,
    editor: &mut Client,
    viewer: &mut Client,
    event: &str,
) -> Result<(String, String)> {
    let edit = format!("/admin/events/{event}/change/");
    let form = editor.get(&edit).await?.expect_status(200);
    assert!(form.text()?.contains("inline.talks.1.speaker"));
    let mut inputs = vec![
        ("version", "1"),
        ("title", "Dawn meetup"),
        ("track", "meet"),
        ("room", "Cedar room"),
        ("inline.talks.0.title", "Meeting: opening"),
        ("inline.talks.0.speaker", "Lee"),
        ("inline.talks.1.title", "Meeting: panel"),
        ("inline.talks.1.speaker", "Park"),
    ];
    viewer.post_form(&edit, &inputs).await?.expect_status(403);
    inputs.push(("inline.talks.0.event", event));
    editor.post_form(&edit, &inputs).await?.expect_status(403);
    inputs.pop();
    let too_long = "x".repeat(81);
    let mut invalid = inputs.clone();
    invalid.pop();
    invalid.push(("inline.talks.1.speaker", &too_long));
    let failure = editor
        .post_form(&format!("{edit}?lang=en"), &invalid)
        .await?
        .expect_status(422);
    assert!(
        failure
            .text()?
            .contains(r#"data-path="inline.talks.1.speaker""#)
    );
    assert!(failure.text()?.contains("Meeting: opening"));
    assert!(
        failure
            .text()?
            .contains(r##"href="#field-inline.talks.1.speaker""##)
    );
    #[cfg(feature = "translations")]
    {
        let html = failure.text()?;
        assert_eq!(html.matches("Use a shorter speaker name.").count(), 2);
        let title = "x".repeat(121);
        let mut duplicate = inputs.clone();
        duplicate
            .iter_mut()
            .find(|(name, _)| *name == "inline.talks.1.title")
            .unwrap()
            .1 = &title;
        let failed = editor
            .post_form(&edit, &duplicate)
            .await?
            .expect_status(422);
        let html = failed.text()?;
        assert!(html.contains(r#"data-path="inline.talks.1.title""#));
        assert_eq!(html.matches("Use a shorter presentation title.").count(), 2);
        assert!(!html.contains("Use a shorter event title."));
    }
    let create = editor
        .post_form(&format!("{edit}?lang=ko"), &inputs)
        .await?
        .expect_status(303);
    let saved = editor.get("/api/presentations/?q=Meeting").await?.json()?;
    let rows = saved["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["event"], event);
        assert_eq!(row["status"], "pending");
        assert_eq!(row["version"], 1);
        let history = app
            .audit(
                "agenda.presentations",
                row["id"].as_str().unwrap().parse().unwrap(),
            )
            .await?;
        assert_eq!(history.len(), 1);
        assert_eq!(
            history[0].request_id,
            create.header("x-request-id").unwrap()
        );
    }
    let key = |speaker: &str| {
        rows.iter().find(|row| row["speaker"] == speaker).unwrap()["id"]
            .as_str()
            .unwrap()
    };
    let (first, second) = (key("Lee"), key("Park"));
    let a = format!("{API}{first}/");
    let b = format!("{API}{second}/");
    let parent = format!("/api/events/{event}/");
    let before = editor.get(&parent).await?.json()?;
    assert_eq!(before["version"], 2);
    assert_eq!(before["note"], "editor-only");
    let left = editor.get(&a).await?.json()?;
    for protected in [
        json!({"version":1,"status":"approved"}),
        json!({"version":1,"event":event}),
    ] {
        editor.patch_json(&a, protected).await?.expect_status(403);
    }
    let right = editor
        .patch_json(&b, json!({"version":1,"speaker":"Kim"}))
        .await?
        .expect_status(200)
        .json()?;

    // An old draft must not undo the independent correction. The parent
    // and its sibling are rolled back, including their audit entries.
    let draft = |revision: &'static str| {
        [
            ("version", "2"),
            ("title", "Dawn conference"),
            ("track", "meet"),
            ("room", "Cedar room"),
            ("inline.talks.0.id", first),
            ("inline.talks.0.version", "1"),
            ("inline.talks.0.title", "Welcome"),
            ("inline.talks.0.speaker", "Lee"),
            ("inline.talks.1.id", second),
            ("inline.talks.1.version", revision),
            ("inline.talks.1.title", "Closing panel"),
            ("inline.talks.1.speaker", "Kim"),
        ]
    };
    let conflict = editor
        .post_form(&edit, &draft("1"))
        .await?
        .expect_status(409);
    let html = conflict.text()?;
    assert!(html.contains("Closing panel"));
    assert!(html.contains(r#"name="inline.talks.1.version" value="1""#));
    assert_eq!(editor.get(&parent).await?.json()?, before);
    assert_eq!(editor.get(&a).await?.json()?, left);
    assert_eq!(editor.get(&b).await?.json()?, right);
    let update = editor
        .post_form(&edit, &draft("2"))
        .await?
        .expect_status(303);
    assert_eq!(
        editor.get(&parent).await?.json()?["title"],
        "Dawn conference"
    );
    assert_eq!(editor.get(&a).await?.json()?["title"], "Welcome");
    assert_eq!(editor.get(&b).await?.json()?["title"], "Closing panel");
    for (resource, id, count) in [
        ("agenda.events", event, 3),
        ("agenda.presentations", first, 2),
        ("agenda.presentations", second, 3),
    ] {
        let history = app.audit(resource, id.parse().unwrap()).await?;
        assert_eq!(history.len(), count);
        assert_eq!(
            history.last().unwrap().request_id,
            update.header("x-request-id").unwrap()
        );
    }
    Ok((first.to_owned(), second.to_owned()))
}

async fn review(
    app: &Application,
    editor: &mut Client,
    viewer: &mut Client,
    first: &str,
    second: &str,
) -> Result<()> {
    let a = format!("{API}{first}/");
    let b = format!("{API}{second}/");
    app.client().get(&a).await?.expect_status(404);
    let list = viewer
        .get("/admin/presentations/")
        .await?
        .expect_status(200);
    assert!(list.text()?.contains("Welcome"));
    assert!(!list.text()?.contains("approve-selected"));
    assert!(list.text()?.replace("&#x2f;", "/").contains(REVIEW));
    let approve = format!("/admin/presentations/{first}/approve/");
    let selected = format!("{REVIEW}?q=Welcome&status=pending&sort=title");
    for (user, editable) in [(&mut *viewer, false), (&mut *editor, true)] {
        let (screen, single) = measure_queries(user.get(&selected)).await;
        let screen = screen?.expect_status(200);
        let html = screen.text()?.replace("&#x2f;", "/").replace("&amp;", "&");
        assert!(
            html.contains("Welcome") && html.contains("Dawn conference") && html.contains("Lee")
        );
        assert!(!html.contains("Closing panel") && !html.contains("editor-only"));
        assert!(html.contains(&format!(r#"action="{REVIEW}""#)));
        assert!(html.contains(&format!("/admin/presentations/{first}/history/")));
        assert_eq!(
            html.contains(&format!("/admin/presentations/{first}/change/")),
            editable
        );
        assert_eq!(html.contains(&approve), editable);
        assert_eq!(html.contains("일괄 심사"), editable);
        if editable {
            // Same editor and query shape. "o" matches both a title
            // (Welcome) and a speaker (Jo) at a different event.
            assert_eq!(html.matches("/history/").count(), 1);
            let broad = format!("{REVIEW}?q=o&status=pending&sort=title");
            let (page, multiple) = measure_queries(user.get(&broad)).await;
            let html = page?.expect_status(200).text()?.replace("&#x2f;", "/");
            assert!(html.contains("Welcome") && html.contains("Dawn conference"));
            assert!(html.contains("Lighting") && html.contains("Cedar panel"));
            assert!(html.contains("Closing panel") && html.contains(CHOOSER));
            let rows = html.matches("/history/").count();
            assert!(rows >= 3 && multiple.rows_returned > single.rows_returned);
            // Session renewal can add a write. Related reads must stay batched.
            assert!(single.fetches > 0);
            assert_eq!(single.fetches, multiple.fetches);
            eprintln!("Agenda review (1 vs {rows} submissions) {single:?} {multiple:?}");
        }
    }
    editor.post_form(REVIEW, &[]).await?.expect_status(405);
    viewer
        .post_form(&approve, &[("version", "2")])
        .await?
        .expect_status(403);
    viewer
        .post_json(&format!("{a}approve/"), json!({"version":2}))
        .await?
        .expect_status(403);
    viewer
        .patch_json(&a, json!({"version":2,"title":"Denied"}))
        .await?
        .expect_status(403);
    editor
        .post_form(&approve, &[("version", "1")])
        .await?
        .expect_status(409);

    // The same outdated selection rolls back every rejection but permits
    // the still-current approval. Follow the actual per-row admin receipt.
    let left = format!("{first}:2");
    let stale = format!("{second}:2");
    let submitted = [("selected", left.as_str()), ("selected", stale.as_str())];
    for (action, result, status) in [
        ("reject", "rolled_back", "pending"),
        ("approve", "completed", "approved"),
    ] {
        let path = format!("/admin/presentations/{action}-selected/");
        let redirect = editor
            .post_form(&path, &submitted)
            .await?
            .expect_status(303);
        let receipt = editor
            .get(redirect.header("location").unwrap())
            .await?
            .expect_status(200);
        let html = receipt.text()?;
        assert!(html.contains(&format!(r#"data-code="{result}""#)));
        assert!(html.contains(r#"data-code="stale_version""#));
        assert_eq!(viewer.get(&a).await?.json()?["status"], status);
        assert_eq!(viewer.get(&b).await?.json()?["status"], "pending");
    }
    let reject = format!("/admin/presentations/{second}/reject/");
    let queue = editor
        .get(&format!("{REVIEW}?q=Closing&status=pending&lang=en"))
        .await?
        .expect_status(200);
    let html = queue.text()?.replace("&#x2f;", "/");
    assert!(html.contains("Presentation review") && html.contains("History"));
    assert!(html.contains("Closing panel") && html.contains("Reject"));
    assert!(html.contains(&format!(r#"action="{reject}""#)));
    assert!(html.contains(r#"name="version" value="3""#));
    editor
        .post_form(&reject, &[("version", "3")])
        .await?
        .expect_status(303);
    let reviewed = viewer.get(&b).await?.json()?;
    assert_eq!(reviewed["status"], "rejected");
    let event = reviewed["event"].as_str().unwrap();
    let form = editor
        .get(&format!("/admin/events/{event}/change/"))
        .await?
        .expect_status(200);
    assert!(!form.text()?.contains("Welcome") && !form.text()?.contains("Closing panel"));
    editor
        .post_json(&format!("{b}approve/"), json!({"version":4}))
        .await?
        .expect_status(403);
    editor
        .delete(&format!("{b}?version=4"))
        .await?
        .expect_status(403);
    let result = editor
        .get(&format!("{REVIEW}?status=approved&q=Welcome&lang=en"))
        .await?
        .expect_status(200);
    let html = result.text()?.replace("&#x2f;", "/");
    assert!(html.contains("Welcome") && !html.contains("Closing panel"));
    assert!(
        !html.contains(&approve)
            && !html.contains(&format!("/admin/presentations/{first}/change/"))
    );
    let planner = app.auth()?.find_user("planner").await?.id.to_string();
    for (id, action, version) in [(first, "agenda.approve", 3), (second, "agenda.reject", 4)] {
        let history = app
            .audit("agenda.presentations", id.parse().unwrap())
            .await?;
        let decision = history.last().unwrap();
        assert_eq!(decision.action, action);
        assert_eq!(decision.version, Some(version));
        assert_eq!(decision.fields, ["status"]);
        let page = viewer
            .get(&format!("/admin/presentations/{id}/history/"))
            .await?
            .expect_status(200);
        assert_eq!(decision.actor_id, planner);
        let marker = format!(r#"data-action="{action}""#);
        let entry = page
            .text()?
            .split_once(marker.as_str())
            .unwrap()
            .1
            .split_once("</li>")
            .unwrap()
            .0;
        assert!(entry.contains(&decision.request_id) && entry.contains(&format!("#{planner}")));
        assert!(
            entry.contains(r#"data-field="status""#) && !entry.contains(r#"data-field="title""#)
        );
        let time = entry
            .split_once(r#"<time datetime=""#)
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        time.parse::<nuages::UtcDateTime>()?;
        assert!(entry.contains(" UTC"));
    }
    let jobs = app.jobs().unwrap();
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let alerts = jobs.notifications().await?;
    let mut submissions = alerts
        .iter()
        .filter(|n| n.resource == "agenda.presentations");
    let sent = submissions.next().unwrap();
    assert_eq!(sent.action, "agenda.approve");
    assert_eq!(sent.object_id, first);
    assert!(submissions.next().is_none());
    Ok(())
}

pub(super) async fn exercise(app: &Application, password: &str) -> Result<()> {
    app.auth()?.create_user("reviewer", password).await?;
    assert!(matches!(
        agenda::grant_viewer(app, "planner").await,
        Err(nuages::Error::Invalid(_))
    ));
    agenda::grant_viewer(app, "reviewer").await?;
    let mut viewer = login(app, "reviewer", password).await?;
    let mut editor = login(app, "planner", password).await?;
    app.client().get(PENDING).await?.expect_status(401);
    app.client().get(REVIEW).await?.expect_status(401);
    let event = schedule(&mut editor, &mut viewer).await?;
    let (first, second) = inline(app, &mut editor, &mut viewer, &event).await?;
    let history = viewer
        .get(&format!("/admin/events/{event}/history/"))
        .await?
        .expect_status(200);
    assert!(!history.text()?.contains("editor-only"));
    let report = format!("/api/events/{event}/report/");
    viewer.get(&report).await?.expect_status(403);
    review(app, &mut editor, &mut viewer, &first, &second).await?;
    closed_event(app, &mut editor, &mut viewer).await?;

    // A saved link and an unsubmitted decision must not outlive the grant.
    let pending = viewer.get("/api/presentations/?q=Lighting").await?.json()?;
    let row = &pending["items"][0];
    let id = row["id"].as_str().unwrap();
    let approve = format!("/admin/presentations/{id}/approve/");
    let screen = editor
        .get(&format!("{REVIEW}?q=Lighting"))
        .await?
        .expect_status(200);
    assert!(screen.text()?.replace("&#x2f;", "/").contains(&approve));
    app.auth()?
        .set_permission("team", "agenda.manage", false)
        .await?;
    let mut former = login(app, "planner", password).await?;
    let home = former.get("/admin/").await?.expect_status(200);
    assert!(!home.text()?.replace("&#x2f;", "/").contains(REVIEW));
    former.get(REVIEW).await?.expect_status(403);
    former
        .post_form(&approve, &[("version", "1")])
        .await?
        .expect_status(403);
    assert_eq!(viewer.get(&format!("{API}{id}/")).await?.json()?, *row);
    assert_eq!(
        app.audit("agenda.presentations", id.parse().unwrap())
            .await?
            .len(),
        1
    );
    Ok(())
}

async fn closed_event(app: &Application, editor: &mut Client, viewer: &mut Client) -> Result<()> {
    let id = event(editor, "Final deadline", "Main hall").await?;
    let path = format!("/api/events/{id}/");
    let form = "/presentations/new/";
    let initial = editor.get(form).await?.expect_status(200);
    assert!(initial.text()?.contains("Final deadline"));
    let first = editor
        .post_json(
            API,
            json!({"event":id,"title":"Earlier proposal","speaker":"Lee"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let prior = format!("{API}{}/", first["id"].as_str().unwrap());
    // Declining a visible event stops new assignments without erasing
    // its existing submissions. A nested write sees the parent's new
    // status inside the same transaction and rolls back the whole edit.
    let rejected = editor
        .patch_json(
            &path,
            json!({
                "version":1,"approved":false,
                "talks":[{"title":"Too late","speaker":"Park"}]
            }),
        )
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(
        rejected["errors"][0]["path"],
        json!(["talks", "0", "event"])
    );
    assert!(editor.get(&path).await?.json()?["approved"].is_null());
    assert_eq!(
        app.audit("agenda.events", id.parse().unwrap()).await?.len(),
        1
    );
    editor
        .patch_json(&path, json!({"version":1,"approved":false}))
        .await?
        .expect_status(200);
    let old = viewer.get(&prior).await?.expect_status(200).json()?;
    assert_eq!(old["event"], id);
    let page = editor
        .get(&format!("/admin/events/{id}/change/"))
        .await?
        .expect_status(200);
    assert!(
        page.text()?.contains("Earlier proposal") && !page.text()?.contains("inline.talks.1.title")
    );
    let attempt = [
        ("event", id.as_str()),
        ("title", "Too late"),
        ("speaker", "Park"),
    ];
    for uri in [form, "/admin/presentations/add/"] {
        let denied = editor.post_form(uri, &attempt).await?.expect_status(422);
        let html = denied.text()?;
        assert!(html.contains("Too late") && !html.contains("Final deadline"));
    }
    editor
        .post_json(API, json!({"event":id,"title":"Too late","speaker":"Park"}))
        .await?
        .expect_status(422);
    assert_eq!(
        editor.get("/api/presentations/?q=Too+late").await?.json()?["items"],
        json!([])
    );
    editor
        .patch_json(&path, json!({"version":2,"approved":true}))
        .await?
        .expect_status(200);
    editor.post_form(form, &attempt).await?.expect_status(303);
    assert_eq!(
        viewer.get("/api/presentations/?q=Too+late").await?.json()?["items"][0]["event"],
        id
    );
    Ok(())
}
