//! The mailbox identifies an existing account. Only signing in to that
//! account in the initiating browser may advance the pending connection.
#![cfg(all(feature = "google", feature = "microsoft"))]

use super::*;

fn other_google() -> Reply {
    Reply::Claims(json!({"sub":"second-google","email":"other@example.test","hd":"example.test"}))
}

async fn create(app: &Application, google: &Mock, identity: Reply, name: &str) -> Result<Value> {
    let mut c = app.client();
    let step = enrollment::begin(google, &mut c, identity).await?;
    let issued = c
        .post_json(&google.api("confirm"), enrollment::signup(&step, name))
        .await?
        .expect_status(201)
        .json()?;
    Ok(issued["user"].clone())
}

async fn request_connection(app: &Application, microsoft: &Mock, c: &mut Client) -> Result<()> {
    let step = enrollment::begin(microsoft, c, Reply::Valid).await?;
    let verified = enrollment::verify(app, microsoft, c, &step, DISPLAY).await?;
    assert_eq!(verified["action"], "connect");
    Ok(())
}

async fn check_methods(c: &mut Client, google: bool, microsoft: bool) -> Result<()> {
    let state = c
        .get("/api/auth/methods/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(state["has_password"], false);
    let providers = state["providers"].as_array().unwrap();
    for (slug, linked) in [("google", google), ("microsoft", microsoft)] {
        let method = providers.iter().find(|p| p["slug"] == slug).unwrap();
        assert_eq!(method["linked"], linked);
        assert_eq!(method["can_unlink"], google && microsoft);
    }
    Ok(())
}

async fn reauthenticate(c: &mut Client, provider: &Mock) -> Result<()> {
    let proof = provider.proof(c, "reauth").await?;
    c.post_json(&provider.api("confirm"), proof)
        .await?
        .expect_status(204);
    Ok(())
}

#[tokio::test]
async fn another_social_login_can_confirm_only_its_own_pending_connection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let google = Mock::new(GOOGLE).await?;
    let microsoft = Mock::new(microsoft::MICROSOFT).await?;
    let accounts = Accounts::email()
        .social_signup()
        .local_mailbox()
        .verification_url("/verify/")
        .reset_url("/recover/");
    let app = start(
        dir.path(),
        google.enable(microsoft.enable(accounts)),
        None,
        false,
    )
    .await?;
    let owner = create(
        &app,
        &google,
        Reply::Claims(json!({"hd":"example.test"})),
        "Owner",
    )
    .await?;
    let other = create(&app, &google, other_google(), "Other").await?;
    assert_ne!(owner["id"], other["id"]);

    // The wrong Google user can log in normally. That must neither link
    // Microsoft to this account nor grant access to the mailbox owner's ticket.
    let mut wrong = app.client();
    request_connection(&app, &microsoft, &mut wrong).await?;
    let login = enrollment::begin(&google, &mut wrong, other_google()).await?;
    assert_eq!(login["action"], "login");
    let signed = wrong
        .post_json(
            &google.api("confirm"),
            json!({
                "action":"login","ticket":login["ticket"]
            }),
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(signed["user"], other);
    wrong
        .get(&microsoft.api("pending"))
        .await?
        .expect_status(422);
    check_methods(&mut wrong, true, false).await?;

    let mut browser = app.client();
    request_connection(&app, &microsoft, &mut browser).await?;
    assert_eq!(google.login(&mut browser).await?, owner);
    check_methods(&mut browser, true, false).await?;
    let current = enrollment::pending(&microsoft, &mut browser).await?;
    assert_eq!(current["action"], "connect");
    let confirm = microsoft.api("confirm");
    let link = json!({"action":"connect","ticket":current["ticket"]});
    let anonymous = app.client().post_json(&confirm, link.clone()).await?;
    assert!(matches!(anonymous.status(), 401 | 422));
    wrong
        .post_json(&confirm, link.clone())
        .await?
        .expect_status(422);
    browser.post_json(&confirm, link).await?.expect_status(204);
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());

    // Remove the original method and return through the newly linked one.
    // A fresh reauthentication cannot authorize removal of the last method.
    assert_eq!(google.login(&mut app.client()).await?, owner);
    assert_eq!(microsoft.login(&mut browser).await?, owner);
    check_methods(&mut browser, true, true).await?;
    reauthenticate(&mut browser, &microsoft).await?;
    browser
        .post_json(&google.api("unlink"), json!({}))
        .await?
        .expect_status(204);
    assert_eq!(microsoft.login(&mut browser).await?, owner);
    check_methods(&mut browser, false, true).await?;
    reauthenticate(&mut browser, &microsoft).await?;
    browser
        .post_json(&microsoft.api("unlink"), json!({}))
        .await?
        .expect_status(409);
    assert_eq!(microsoft.login(&mut app.client()).await?, owner);
    app.close().await;
    Ok(())
}
