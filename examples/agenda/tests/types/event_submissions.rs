//! The ordinary event form and JSON client share the standalone review desk.
//! A draft may omit submissions. Only a pending submission can be withdrawn.
use nuages::{Application, Client, Result};
use serde_json::{Value, json};

const EVENT: &str = "agenda.events";
const PRESENTATION: &str = "agenda.presentations";
const ROSTER: &str = "/api/presentations/?q=Studio";

fn submission<'a>(roster: &'a Value, title: &str) -> &'a Value {
    roster["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["title"] == title)
        .unwrap()
}

async fn history(
    app: &Application,
    request: &str,
    changes: &[(&str, &str, usize, &str)],
) -> Result<()> {
    for &(resource, id, count, action) in changes {
        let log = app.audit(resource, id.parse().unwrap()).await?;
        assert_eq!(log.len(), count);
        let last = log.last().unwrap();
        assert_eq!(last.request_id, request);
        assert_eq!(last.action, action);
    }
    Ok(())
}

pub(super) async fn exercise(app: &Application, c: &mut Client, other: &str) -> Result<()> {
    let create = c
        .post_json(
            "/api/events/",
            json!({
                "title":"Studio session","track":"jazz","room":"A",
                "talks":[
                    {"title":"Studio opening","speaker":"Ahn"},
                    {"title":"Studio duet","speaker":"Lee"},
                    {"title":"Studio panel","speaker":"Park"}
                ]
            }),
        )
        .await?
        .expect_status(201);
    let parent = create.json()?;
    let event = parent["id"].as_str().unwrap();
    let api = format!("/api/events/{event}/");
    let roster = c.get(ROSTER).await?.expect_status(200).json()?;
    let rows = roster["items"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter()
            .all(|row| row["event"] == event && row["status"] == "pending" && row["version"] == 1)
    );
    let id = |name| submission(&roster, name)["id"].as_str().unwrap();
    let (first, second, omitted) = (id("Studio opening"), id("Studio duet"), id("Studio panel"));
    let request = create.header("x-request-id").unwrap();
    let original = [
        (EVENT, event, 1, "create"),
        (PRESENTATION, first, 1, "create"),
        (PRESENTATION, second, 1, "create"),
        (PRESENTATION, omitted, 1, "create"),
    ];
    history(app, request, &original).await?;

    // A separate event has its own submission. Knowing its key does not
    // authorize changing or moving it as part of the Studio draft.
    let away = c
        .post_json(
            "/api/presentations/",
            json!({
                "event":other, "title":"Studio guest", "speaker":"Jo"
            }),
        )
        .await?
        .expect_status(201)
        .json()?;
    let before = c.get(ROSTER).await?.json()?;
    let draft = json!({
        "version":1, "room":"B",
        "talks":[
            {"id":first,"version":1,"delete":true},
            {"id":second,"version":1,"speaker":"Kim"},
            {"title":"Studio finale","speaker":"Han"}
        ]
    });
    let reader = app.test_user("studioreader").await?;
    agenda::grant_viewer(app, "studioreader").await?;
    reader
        .login()
        .await?
        .patch_json(&api, draft.clone())
        .await?
        .expect_status(403);
    for (row, status) in [
        (json!({"id":away["id"],"version":1,"delete":true}), 404),
        (json!({"id":second,"version":1,"event":other}), 403),
        (json!({"id":second,"version":1,"status":"approved"}), 403),
    ] {
        let mut invalid = draft.clone();
        invalid["talks"][1] = row;
        c.patch_json(&api, invalid).await?.expect_status(status);
    }
    let mut invalid = draft.clone();
    invalid["talks"][1]["speaker"] = "x".repeat(81).into();
    let issue = c
        .patch_json(&format!("{api}?lang=en"), invalid)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(issue["errors"][0]["path"], json!(["talks", "1", "speaker"]));
    #[cfg(feature = "translations")]
    {
        assert_eq!(issue["errors"][0]["message"], "Use a shorter speaker name.");
        let mut invalid = draft.clone();
        invalid["talks"][1]["title"] = "x".repeat(121).into();
        let issue = c
            .patch_json(&format!("{api}?lang=en"), invalid)
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(issue["errors"][0]["path"], json!(["talks", "1", "title"]));
        assert_eq!(
            issue["errors"][0]["message"],
            "Use a shorter presentation title."
        );
    }
    assert_eq!(c.get(&api).await?.json()?, parent);
    assert_eq!(c.get(ROSTER).await?.json()?, before);
    history(app, request, &original).await?;

    // An independent correction must survive a stale draft, including its
    // audit entry. Retry only after reading and accepting that correction.
    let correction = c
        .patch_json(
            &format!("/api/presentations/{second}/"),
            json!({"version":1,"title":"Studio duo"}),
        )
        .await?
        .expect_status(200);
    let corrected = c.get(ROSTER).await?.json()?;
    c.patch_json(&api, draft.clone()).await?.expect_status(409);
    assert_eq!(c.get(&api).await?.json()?, parent);
    assert_eq!(c.get(ROSTER).await?.json()?, corrected);
    history(
        app,
        correction.header("x-request-id").unwrap(),
        &[(PRESENTATION, second, 2, "edit")],
    )
    .await?;
    let mut retry = draft;
    retry["talks"][1]["version"] = correction.json()?["version"].clone();
    let saved = c.patch_json(&api, retry).await?.expect_status(200);
    assert_eq!(saved.json()?["room"], "B");
    c.get(&format!("/api/presentations/{first}/"))
        .await?
        .expect_status(404);
    let current = c.get(ROSTER).await?.json()?;
    assert_eq!(current["items"].as_array().unwrap().len(), 4);
    assert_eq!(submission(&current, "Studio guest"), &away);
    assert_eq!(
        submission(&current, "Studio panel"),
        submission(&before, "Studio panel")
    );
    assert_eq!(submission(&current, "Studio duo")["speaker"], "Kim");
    let finale = submission(&current, "Studio finale");
    assert_eq!(finale["event"], event);
    let new_id = finale["id"].as_str().unwrap();
    history(
        app,
        saved.header("x-request-id").unwrap(),
        &[
            (EVENT, event, 2, "edit"),
            (PRESENTATION, first, 2, "delete"),
            (PRESENTATION, second, 3, "edit"),
            (PRESENTATION, new_id, 1, "create"),
        ],
    )
    .await?;
    history(app, request, &[(PRESENTATION, omitted, 1, "create")]).await?;

    // Only the dedicated review action can change status. A reviewed
    // submission cannot be removed even with its current revision.
    c.post_json(
        &format!("/api/presentations/{omitted}/reject/"),
        json!({"version":1}),
    )
    .await?
    .expect_status(200);
    c.patch_json(
        &api,
        json!({"version":2,"room":"C","talks":[
            {"id":omitted,"version":2,"delete":true}
        ]}),
    )
    .await?
    .expect_status(403);
    assert_eq!(c.get(&api).await?.json()?, saved.json()?);
    assert_eq!(
        submission(&c.get(ROSTER).await?.json()?, "Studio panel")["status"],
        "rejected"
    );

    #[cfg(feature = "html")]
    form(app, c, event, second, new_id).await?;
    Ok(())
}

#[cfg(feature = "html")]
async fn form(
    app: &Application,
    c: &mut Client,
    event: &str,
    second: &str,
    finale: &str,
) -> Result<()> {
    let edit = format!("/events/{event}/edit/");
    let page = c.get(&edit).await?.expect_status(200);
    assert!(page.text()?.contains("inline.talks.0.delete"));
    assert!(!page.text()?.contains("Studio panel"));
    let api = format!("/api/events/{event}/");
    let parent = c.get(&api).await?.json()?;
    let roster = c.get(ROSTER).await?.json()?;
    // Browser controls on a checked row still submit their original values.
    let too_long = "x".repeat(81);
    let draft = |remove, title, speaker| {
        [
            ("version", "2"),
            ("title", "Studio session"),
            ("track", "jazz"),
            ("room", "C"),
            ("inline.talks.0.id", remove),
            ("inline.talks.0.version", "1"),
            ("inline.talks.0.title", title),
            ("inline.talks.0.speaker", "Han"),
            ("inline.talks.0.delete", "on"),
            ("inline.talks.1.id", second),
            ("inline.talks.1.version", "3"),
            ("inline.talks.1.title", "Studio duo"),
            ("inline.talks.1.speaker", speaker),
            ("inline.talks.2.title", "Studio <encore>"),
            ("inline.talks.2.speaker", "Yun"),
        ]
    };
    let failure = c
        .post_form(
            &format!("{edit}?lang=en"),
            &draft(finale, "Studio finale", too_long.as_str()),
        )
        .await?
        .expect_status(422);
    let html = failure.text()?;
    assert!(html.contains(r#"data-path="inline.talks.1.speaker""#));
    assert!(html.contains(r##"href="#field-inline.talks.1.speaker""##));
    #[cfg(feature = "translations")]
    {
        assert!(html.contains("Presentation proposals"));
        assert!(html.contains("Event title") && html.contains("Presentation title"));
        assert_eq!(html.matches("Use a shorter speaker name.").count(), 2);
    }
    assert!(html.contains("Studio &lt;encore&gt;") && !html.contains("Studio <encore>"));
    assert!(
        html.split("<input")
            .filter_map(|s| s.split_once('>'))
            .any(|(tag, _)| tag.contains("inline.talks.0.delete") && tag.contains("checked"))
    );
    let other = submission(&roster, "Studio guest")["id"].as_str().unwrap();
    let foreign = c
        .post_form(
            &format!("{edit}?lang=ko"),
            &draft(other, "Unrelated draft", "Shin"),
        )
        .await?
        .expect_status(404);
    let html = foreign.text()?;
    assert!(!html.contains("Unrelated draft") && !html.contains("Studio guest"));
    assert!(!html.contains(r#"name="inline.talks.0.id""#));
    assert!(html.contains("inline.talks.1.speaker") && html.contains("Shin"));
    assert!(html.contains("inline.talks.2.title") && html.contains("Studio &lt;encore&gt;"));
    assert_eq!(c.get(&api).await?.json()?, parent);
    assert_eq!(c.get(ROSTER).await?.json()?, roster);

    let saved = c
        .post_form(&edit, &draft(finale, "Studio finale", "Shin"))
        .await?
        .expect_status(303);
    let after = c.get(ROSTER).await?.json()?;
    c.get(&format!("/api/presentations/{finale}/"))
        .await?
        .expect_status(404);
    assert_eq!(c.get(&api).await?.json()?["room"], "C");
    assert_eq!(submission(&after, "Studio duo")["speaker"], "Shin");
    let encore = submission(&after, "Studio <encore>");
    assert_eq!(encore["event"], event);
    history(
        app,
        saved.header("x-request-id").unwrap(),
        &[
            (EVENT, event, 3, "edit"),
            (PRESENTATION, finale, 2, "delete"),
            (PRESENTATION, second, 4, "edit"),
            (PRESENTATION, encore["id"].as_str().unwrap(), 1, "create"),
        ],
    )
    .await
}
