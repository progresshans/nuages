#![cfg(feature = "html")]

use nuages::{Application, Client, Result};

async fn board() -> Result<(tempfile::TempDir, Application)> {
    let root = tempfile::Builder::new().rand_bytes(24).tempdir()?;
    let project = board_app::app().project(root.path())?;
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    Ok((root, project.start().await?))
}

async fn staff_browser(app: &Application, password: &str) -> Result<Client> {
    let staff = app.auth()?.create_user("editor", password).await?;
    app.auth()?
        .provision_staff(staff.id, "editors", "board.publish")
        .await?;
    let mut editor = app.client();
    login(&mut editor, "editor", password).await?;
    Ok(editor)
}

async fn login(browser: &mut Client, name: &str, password: &str) -> Result<()> {
    browser
        .post_form(
            "/auth/login/",
            &[("username", name), ("password", password)],
        )
        .await?
        .expect_status(303);
    Ok(())
}

async fn signup(browser: &mut Client, password: &str) -> Result<()> {
    let page = browser.get("/auth/signup/").await?.expect_status(200);
    assert!(page.text()?.contains(r#"name="csrf""#));
    // With no-referrer browsers turn a form POST's Origin into null.
    // This route must send just the origin, not a password reset path.
    assert_eq!(page.header("referrer-policy"), Some("strict-origin"));
    browser
        .raw(
            "POST",
            "/auth/signup/",
            &[
                ("Origin", "http://127.0.0.1:8000"),
                ("Content-Type", "application/x-www-form-urlencoded"),
            ],
            b"csrf=invalid",
        )
        .await?
        .expect_status(403);

    let mut labels = vec![];
    for lang in ["en", "ko"] {
        // The language preference must survive the next form submission.
        browser
            .get(&format!("/auth/signup/?lang={lang}"))
            .await?
            .expect_status(200);
        let response = browser
            .post_form(
                "/auth/signup/",
                &[
                    ("username", "writer"),
                    ("password", password),
                    ("password_confirm", "mismatch-marker"),
                ],
            )
            .await?
            .expect_status(422);
        let html = response.text()?;
        let message = nuages::auth::message("password_mismatch", lang == "ko").unwrap();
        assert!(html.contains(message));
        labels.push(message);
        assert!(html.contains(r#"data-code="password_mismatch""#));
        assert!(html.contains(r#"data-path="password_confirm""#));
        assert!(html.contains(r#"value="writer""#));
        assert!(!html.contains(password) && !html.contains("mismatch-marker"));
    }
    assert_ne!(labels[0], labels[1]);
    browser
        .post_form(
            "/auth/signup/",
            &[
                ("username", "writer"),
                ("password", password),
                ("password_confirm", password),
            ],
        )
        .await?
        .expect_status(303);
    assert!(browser.get("/api/session/").await?.json()?["user"].is_null());
    login(browser, "writer", password).await
}

#[tokio::test]
async fn writer_draft_editor_approval_and_public_html_share_a_record() -> Result<()> {
    let (root, app) = board().await?;
    let password = root.path().file_name().unwrap().to_str().unwrap();
    let mut writer = app.client();
    signup(&mut writer, password).await?;

    let form = writer.get("/articles/new/").await?.expect_status(200);
    assert!(form.text()?.contains(r#"name="title""#));
    assert!(form.text()?.contains(r#"name="content""#));
    assert!(!form.text()?.contains("review_note"));
    let long = "🌅".repeat(121);
    let content = "First line\n</textarea><em>literal text</em>";
    let invalid = writer
        .post_form("/articles/new/", &[("title", &long), ("content", content)])
        .await?
        .expect_status(422);
    let html = invalid.text()?;
    assert!(html.contains(r#"data-code="too_long""#));
    assert!(html.contains(&long));
    assert!(html.contains("&lt;em&gt;literal text") && !html.contains("<em>literal text"));

    let title = "Saffron <b>sky</b>";
    let created = writer
        .post_form("/articles/new/", &[("title", title), ("content", content)])
        .await?
        .expect_status(303);
    let mine = writer.get("/api/mine/").await?.expect_status(200).json()?;
    let post = &mine["items"][0];
    let id = post["id"].as_str().unwrap();
    let detail = format!("/articles/{id}/");
    assert_eq!(created.header("location"), Some(detail.as_str()));
    assert_eq!(post["author"]["username"], "writer");
    assert_eq!(post["title"], title);
    assert_eq!(post["published"], false);
    assert!(post.get("review_note").is_none());
    let edit = writer
        .get(&format!("{detail}edit/"))
        .await?
        .expect_status(200);
    assert!(edit.text()?.contains("Saffron &lt;b&gt;sky"));
    assert!(!edit.text()?.contains("review_note"));
    writer.get("/admin/articles/").await?.expect_status(403);
    let mut reader = app.client();
    reader.get(&detail).await?.expect_status(404);

    let mut editor = staff_browser(&app, password).await?;
    let change = format!("/admin/articles/{id}/change/");
    let textarea = |html: &str, name: &str| {
        html.split("<textarea").skip(1).any(|part| {
            part.split_once('>')
                .is_some_and(|(attrs, _)| attrs.contains(&format!(r#"name="{name}""#)))
        })
    };
    let form = editor.get(&change).await?.expect_status(200);
    assert!(textarea(form.text()?, "review_note"));
    assert!(!textarea(form.text()?, "title"));

    // An API edit can introduce line breaks even in a normally single-line
    // title. A browser submits these as CRLF, including at the length limit.
    let api = format!("/api/articles/{id}/");
    let private = "private review marker";
    let note = format!("{private}\nSecond line\r\n");
    let title = format!("{title}\n{}", "x".repeat(119 - title.chars().count()));
    let seeded = editor
        .patch_json(
            &api,
            serde_json::json!({
                "title": title, "review_note": note, "version": post["version"]
            }),
        )
        .await?
        .expect_status(200)
        .json()?;
    let form = editor.get(&change).await?.expect_status(200);
    assert!(textarea(form.text()?, "title"));
    assert!(form.text()?.contains(private));
    let version = seeded["version"].to_string();
    let revised = "Edited body";
    editor
        .post_form(
            &change,
            &[
                ("title", &title.replace('\n', "\r\n")),
                ("content", revised),
                ("review_note", &format!("{private}\r\nSecond line\r\n")),
                ("version", &version),
            ],
        )
        .await?
        .expect_status(303);
    assert!(editor.get(&change).await?.text()?.contains(private));
    assert!(!writer.get(&detail).await?.text()?.contains(private));

    let updated = editor.get(&api).await?.expect_status(200).json()?;
    assert_eq!(updated["content"], revised);
    assert_eq!(updated["title"], title);
    assert_eq!(updated["review_note"], note);
    let revision = updated["version"].to_string();
    assert_ne!(revision, version);
    let queue = editor
        .get("/admin/articles/?q=Saffron&published=false")
        .await?
        .expect_status(200);
    assert!(queue.text()?.contains("writer"));
    assert!(
        queue
            .text()?
            .contains(&format!(r#"value="{id}:{revision}""#))
    );
    assert!(!queue.text()?.contains(private));
    assert!(queue.text()?.contains("Export titles"));
    let selected = format!("{id}:{revision}");
    let export = editor
        .post_form(
            "/admin/articles/actions/export/?q=Saffron&published=false",
            &[("selected", &selected)],
        )
        .await?
        .expect_status(200);
    assert_eq!(export.json()?, serde_json::json!([[title, false]]));
    assert!(!export.text()?.contains(private));
    writer
        .post_form(
            "/admin/articles/actions/export/",
            &[("selected", &selected)],
        )
        .await?
        .expect_status(403);
    editor
        .post_json("/api/articles/actions/export/", serde_json::json!({}))
        .await?
        .expect_status(404);
    editor
        .post_form(
            &format!("/admin/articles/{id}/publish/"),
            &[("version", &revision)],
        )
        .await?
        .expect_status(303);

    let visible = reader.get(&detail).await?.expect_status(200);
    assert!(visible.text()?.contains("Saffron &lt;b&gt;sky"));
    assert!(!visible.text()?.contains(private));
    let public = reader.get(&api).await?.expect_status(200).json()?;
    assert_eq!(public["id"], post["id"]);
    assert_eq!(public["published"], true);
    assert!(public.get("review_note").is_none());
    app.close().await;

    // Check the context passed to project code, independently of which
    // authorized fields the built-in template chooses to display.
    let override_html = "{% extends 'base.html' %}{% block main %}Custom {{ record.title }}{% if record.review_note is defined %}private-key-present{% endif %}{% endblock %}";
    let reopened = board_app::app()
        .template("detail.html", override_html)
        .project(root.path())?
        .start()
        .await?;
    let custom = reopened.client().get(&detail).await?.expect_status(200);
    assert!(custom.text()?.contains("Custom Saffron &lt;b&gt;sky"));
    assert!(!custom.text()?.contains("private-key-present"));
    reopened.close().await;
    Ok(())
}

#[tokio::test]
async fn reset_form_uses_the_verified_mailbox_and_never_reflects_an_expired_link() -> Result<()> {
    let (root, app) = board().await?;
    let password = root.path().file_name().unwrap().to_str().unwrap();
    let author = app.auth()?.create_user("author", password).await?;
    app.auth()?
        .set_verified_email(author.id, "author@example.test")
        .await?;
    let mut user = app.client();
    let reset = "/auth/password/reset/";
    let confirm = "/auth/password/confirm/";
    let form = user.get(reset).await?.expect_status(200);
    assert!(form.text()?.contains(r#"name="username""#));
    user.post_form(reset, &[("username", "author")])
        .await?
        .expect_status(303);
    let mail = app.auth()?.take_mail().unwrap();
    let link = mail.link(confirm);
    let page = user.get(&link).await?.expect_status(200);
    assert!(page.text()?.contains(r#"name="token""#));
    assert_eq!(page.text()?.matches(mail.token.as_str()).count(), 1);
    assert!(!page.text()?.contains(&mail.to));
    let new_password = format!("{password}-new");
    user.post_form(
        confirm,
        &[
            ("token", &mail.token),
            ("password", &new_password),
            ("password_confirm", &new_password),
        ],
    )
    .await?
    .expect_status(303);
    let used = user.get(&link).await?.expect_status(422);
    assert!(!used.text()?.contains(&mail.token));
    login(&mut user, "author", &new_password).await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn bulk_approval_rejects_duplicates_then_reports_each_draft_independently() -> Result<()> {
    let (root, app) = board().await?;
    let password = root.path().file_name().unwrap().to_str().unwrap();
    let mut editor = staff_browser(&app, password).await?;
    let bulk = "/admin/articles/publish-selected/";
    for title in ["Ready", "Outdated"] {
        editor
            .post_form(
                "/admin/articles/add/",
                &[("title", title), ("content", "Article")],
            )
            .await?
            .expect_status(303);
    }
    let before = editor.get("/api/mine/").await?.expect_status(200).json()?;
    let stale = &before["items"][0];
    let good = &before["items"][1];
    let stale_id = stale["id"].as_str().unwrap();
    let good_id = good["id"].as_str().unwrap();
    let old = stale["version"].to_string();
    let first = format!("{stale_id}:{old}");
    let second = format!("{good_id}:{}", good["version"]);

    editor
        .post_form(bulk, &[("selected", &second), ("selected", &second)])
        .await?
        .expect_status(400);
    let untouched = editor.get("/api/mine/").await?.expect_status(200).json()?;
    assert_eq!(before, untouched);

    let change = format!("/admin/articles/{stale_id}/change/");
    let update = |title| {
        [
            ("title", title),
            ("content", "Article"),
            ("version", old.as_str()),
        ]
    };
    editor
        .post_form(&change, &update("New title"))
        .await?
        .expect_status(303);
    let conflict = editor
        .post_form(&change, &update("Stale edit"))
        .await?
        .expect_status(409);
    assert!(conflict.text()?.contains("Stale edit"));
    assert!(
        conflict
            .text()?
            .contains(&format!(r#"name="version" value="{old}""#))
    );

    let redirect = editor
        .post_form(bulk, &[("selected", &first), ("selected", &second)])
        .await?
        .expect_status(303);
    let location = redirect.header("location").unwrap();
    let key = location.strip_prefix("/admin/articles/?result=").unwrap();
    assert!(!key.is_empty() && !key.contains('&'));
    let result = editor.get(location).await?.expect_status(200);
    let html = result.text()?;
    assert!(html.contains(&format!(
        r#"data-id="{stale_id}" data-code="stale_version""#
    )));
    assert!(html.contains(&format!(r#"data-id="{good_id}" data-code="published""#)));

    let after = editor.get("/api/mine/").await?.expect_status(200).json()?;
    assert_eq!(after["items"][0]["published"], false);
    assert_eq!(after["items"][0]["title"], "New title");
    assert_eq!(after["items"][1]["published"], true);
    app.close().await;
    Ok(())
}
