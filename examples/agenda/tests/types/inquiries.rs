//! Real browser sessions, the app's public form and the protected staff inbox.
use nuages::{Application, Client, Result, UtcDateTime};
use serde_json::{Value, json};

const API: &str = "/api/inquiries/";
const INBOX: &str = "/api/staff/inquiries/";
const FORM: &str = "/inquiries/";
const SUBJECT: &str = "Jazz <trio>";
const QUESTION: &str = "When do doors open?";
const ORIGIN: &str = "http://127.0.0.1:8000";

async fn invalid(app: &Application) -> Result<()> {
    let mut visitor = app.client();
    visitor.get(INBOX).await?.expect_status(401);
    let spec = visitor
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let inbox =
        &spec["paths"][INBOX]["get"]["responses"]["200"]["content"]["application/json"]["schema"];
    assert_eq!(inbox["additionalProperties"], false);
    assert_eq!(inbox["properties"]["page"]["minimum"], 1);
    let message = &inbox["properties"]["items"]["items"]["properties"];
    assert!(message.get("received_at").is_some());
    assert!(message.get("submission").is_none());
    let submit = &spec["paths"][API]["post"];
    assert_eq!(submit["x-guest"], true);
    assert_eq!(submit["x-rate-limit"]["requests"], 5);
    assert_eq!(submit["x-rate-limit"]["scope"], "session");
    assert_eq!(submit["security"], json!([{"session":[]}]));
    let fields = &submit["requestBody"]["content"]["application/json"]["schema"]["properties"];
    assert_eq!(fields["message"]["else"]["maxLength"], 2000);
    assert_eq!(fields["subject"]["else"]["maxLength"], 120);
    assert_eq!(fields["contact"]["else"]["maxLength"], 160);
    assert_eq!(fields["contact"]["x-empty-as-null"], true);
    assert!(fields.get("submission").is_none() && fields.get("received_at").is_none());

    let csrf = visitor.csrf().await?;
    let valid = br#"{"subject":"Access","message":"Can I bring a bicycle?"}"#;
    for (origin, token) in [
        ("https://other.example.test", csrf.as_str()),
        (ORIGIN, "wrong"),
    ] {
        visitor
            .raw(
                "POST",
                API,
                &[
                    ("origin", origin),
                    ("content-type", "application/json"),
                    ("x-csrf-token", token),
                ],
                valid,
            )
            .await?
            .expect_status(403);
    }
    let invalid = visitor
        .post_json(API, json!({"subject":"  ","message":"Do not echo"}))
        .await?
        .expect_status(422);
    assert_eq!(invalid.json()?["errors"][0]["path"], json!(["subject"]));
    assert!(!invalid.text()?.contains("Do not echo"));
    visitor
        .post_json(
            API,
            json!({"subject":"Access","message":"x".repeat(32 * 1024)}),
        )
        .await?
        .expect_status(413);
    #[cfg(feature = "html")]
    {
        let guide = visitor.get("/guide/jazz/").await?.expect_status(200);
        assert!(guide.text()?.replace("&#x2f;", "/").contains(FORM));
        visitor.get(FORM).await?.expect_status(200);
        let long = "가".repeat(2001);
        let page = visitor
            .post_form(FORM, &[("subject", SUBJECT), ("message", &long)])
            .await?
            .expect_status(422);
        assert!(page.text()?.contains(r#"data-path="message""#));
        assert!(page.text()?.contains("Jazz &lt;trio&gt;"));
    }
    #[cfg(not(feature = "html"))]
    visitor.get(FORM).await?.expect_status(404);
    Ok(())
}

pub(super) async fn exercise(
    app: &Application,
    editor: &mut Client,
    password: &str,
) -> Result<Value> {
    invalid(app).await?;
    assert_eq!(
        editor.get(INBOX).await?.expect_status(200).json()?["items"],
        json!([])
    );

    // Two tabs submit the same question concurrently. Vary field order, outer
    // whitespace and omission of the optional control across the requests.
    let mut browser = app.client();
    let csrf = browser.csrf().await?;
    let mut tab = browser.clone();
    let headers = [
        ("origin", ORIGIN),
        ("content-type", "application/json"),
        ("x-csrf-token", csrf.as_str()),
    ];
    let first = br#"{"subject":"  Jazz <trio>  ","message":"When do doors open?"}"#;
    let second = br#"{"message":"When do doors open?","contact":null,"subject":"Jazz <trio>"}"#;
    let (a, b) = tokio::join!(
        browser.raw("POST", API, &headers, first),
        tab.raw("POST", API, &headers, second)
    );
    for response in [a?, b?] {
        assert_eq!(
            response.expect_status(200).json()?,
            json!({"received":true})
        );
    }
    #[cfg(feature = "html")]
    {
        let redirect = tab
            .post_form(
                FORM,
                &[("subject", SUBJECT), ("message", QUESTION), ("contact", "")],
            )
            .await?
            .expect_status(303);
        let path = redirect.header("location").unwrap();
        assert_eq!(path, "/inquiries/received/");
        let receipt = tab.get(path).await?.expect_status(200);
        assert!(!receipt.text()?.contains(QUESTION));
    }
    let stored = editor.get(INBOX).await?.json()?;
    let rows = stored["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["subject"], SUBJECT);
    assert_eq!(rows[0]["message"], QUESTION);
    assert!(rows[0]["contact"].is_null());
    assert!(rows[0].get("submission").is_none());
    let received = rows[0]["received_at"].as_str().unwrap();
    let instant = received.parse::<UtcDateTime>()?;
    assert_eq!(instant.to_string(), received);

    // Changing the question creates another message. The contact is private
    // and is rendered as text, never as an automatically trusted link.
    let followup = json!({"subject":SUBJECT,"message":"Any stairs?", "contact":"Lee <desk>"});
    #[cfg(feature = "html")]
    browser
        .post_form(
            FORM,
            &[
                ("subject", SUBJECT),
                ("message", "Any stairs?"),
                ("contact", "Lee <desk>"),
            ],
        )
        .await?
        .expect_status(303);
    let reply = browser.post_json(API, followup).await?.expect_status(200);
    assert_eq!(reply.json()?, json!({"received":true}));
    app.auth()?.create_user("inquiry_reader", password).await?;
    agenda::grant_viewer(app, "inquiry_reader").await?;
    browser
        .post_json(
            "/api/auth/login/",
            json!({"username":"inquiry_reader","password":password}),
        )
        .await?
        .expect_status(200);
    let same = json!({"subject":SUBJECT,"message":QUESTION,"contact":"   "});
    let stale = tab.post_json(API, same.clone()).await?.expect_status(403);
    assert!(stale.header("set-cookie").is_none());
    browser.get(INBOX).await?.expect_status(403);
    #[cfg(feature = "html")]
    {
        let page = "/staff/inquiries/";
        let menu = "/admin/events/pages/inquiries/";
        for path in [menu, page] {
            browser.get(path).await?.expect_status(403);
        }
        for (user, allowed) in [(&mut *editor, true), (&mut browser, false)] {
            let home = user.get("/admin/").await?.expect_status(200);
            assert_eq!(home.text()?.replace("&#x2f;", "/").contains(menu), allowed);
        }
        let link = editor.get(menu).await?.expect_status(303);
        let inbox = editor
            .get(link.header("location").unwrap())
            .await?
            .expect_status(200);
        let html = inbox.text()?;
        assert!(html.contains("Jazz &lt;trio&gt;") && html.contains("Lee &lt;desk&gt;"));
        assert!(!html.contains("Lee <desk>"));
        let (date, time) = instant.to_local("Asia/Seoul")?;
        assert!(html.contains(&format!(
            r#"<time datetime="{received}">{date} {time} KST</time>"#
        )));
    }
    // A distinct guest and the newly signed-in browser can independently
    // ask the same question. Neither can read the other submissions.
    browser
        .post_json(API, same.clone())
        .await?
        .expect_status(200);
    app.client().post_json(API, same).await?.expect_status(200);
    let saved = editor.get(INBOX).await?.expect_status(200).json()?;
    let rows = saved["items"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows.iter().filter(|row| row["message"] == QUESTION).count(),
        3
    );
    assert!(
        rows.iter()
            .filter(|r| r["message"] == QUESTION)
            .all(|r| r["contact"].is_null())
    );
    assert_eq!(rows[2]["contact"], "Lee <desk>");
    Ok(saved)
}

pub(super) async fn reopen(app: &Application, password: &str, stored: Value) -> Result<()> {
    let mut planner = app.client();
    planner
        .post_json(
            "/api/auth/login/",
            json!({"username":"planner","password":password}),
        )
        .await?
        .expect_status(200);
    assert_eq!(planner.get(INBOX).await?.expect_status(200).json()?, stored);
    Ok(())
}
