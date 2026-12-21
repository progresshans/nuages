use super::{
    Accounts, Mock, ORIGIN, PENDING, Result, SESSION, json,
    pages::{HTML_CONFIRM, LOGIN, attribute, begin, submit},
    start, token,
};

const ADDRESS: &str = "member@example.test";
const MEMBER: &str = "ExistingMember";

#[tokio::test]
async fn verifying_a_matching_address_needs_local_login_and_explicit_approval() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    server.expect_email_scope(true);
    server.email_response(Some(
        json!([{"email":ADDRESS,"primary":true,"verified":true}]),
    ));
    let accounts = Accounts::email().social_signup().local_mailbox();
    let app = start(root.path(), server.enable(accounts), true).await?;
    let password = token()?;
    let owner = app.auth()?.create_user(MEMBER, &password).await?;
    app.auth()?.set_verified_email(owner.id, ADDRESS).await?;

    let mut browser = app.client();
    let page = begin(&server, &mut browser).await?;
    assert!(page.text()?.contains(r#"name="action" value="email""#));
    assert!(page.text()?.contains(&format!(r#"value="{ADDRESS}""#)));
    let ticket = attribute(page.text()?, "name=\"ticket\" value=\"");
    let sent = submit(
        &mut browser,
        &page,
        &[("action", "email"), ("ticket", ticket), ("email", ADDRESS)],
    )
    .await?
    .expect_status(202);
    let mail = app.auth()?.take_mail().unwrap();
    assert!(mail.is_verification() && mail.to == ADDRESS);
    assert!(!sent.text()?.contains(ticket) && !sent.text()?.contains(&mail.token));

    // Reading the same link twice must leave the ownership decision to POST.
    let url = mail.url();
    let path = url.strip_prefix(ORIGIN).unwrap();
    assert!(path.starts_with("/auth/github/verify/?token="));
    browser.get(path).await?.expect_status(200);
    let check = browser.get(path).await?.expect_status(200);
    assert_eq!(check.text()?.matches(&mail.token).count(), 1);
    let secret = attribute(check.text()?, "name=\"token\" value=\"");
    assert!(secret == mail.token);
    let verified = submit(&mut browser, &check, &[("token", secret)])
        .await?
        .expect_status(303);
    assert!(verified.header("location") == Some(HTML_CONFIRM));

    // Compare the pending ticket across session rotation. The anonymous
    // HTML page itself must not expose the pending profile or ticket.
    let pending = browser.get(PENDING).await?.expect_status(200).json()?;
    let before = pending["ticket"].as_str().unwrap();
    let prompt = browser.get(HTML_CONFIRM).await?.expect_status(200);
    let html = prompt.text()?.replace("&#x2f;", "/");
    assert!(html.contains(&format!(r#"href="{LOGIN}""#)));
    for hidden in [before, ADDRESS, MEMBER, "Octo", r#"name="ticket""#] {
        assert!(!html.contains(hidden));
    }

    let login = browser.get(LOGIN).await?.expect_status(200);
    let wrong = token()?;
    let retry = submit(
        &mut browser,
        &login,
        &[("email", ADDRESS), ("password", &wrong)],
    )
    .await?
    .expect_status(422);
    assert!(!retry.text()?.contains(&wrong));
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());
    let resumed = submit(
        &mut browser,
        &retry,
        &[("email", ADDRESS), ("password", &password)],
    )
    .await?
    .expect_status(303);
    assert!(resumed.header("location") == Some(HTML_CONFIRM));
    let settings = browser.get("/auth/github/").await?.expect_status(200);
    assert!(settings.text()?.contains(r#"name="action" value="link""#));

    let approval = browser.get(HTML_CONFIRM).await?.expect_status(200);
    let html = approval.text()?;
    assert!(html.contains(MEMBER) && html.contains("@Octo"));
    assert!(html.contains(r#"name="action" value="connect""#));
    assert!(!html.contains(r#"name="password""#));
    let fresh = attribute(html, "name=\"ticket\" value=\"");
    assert!(fresh != before);
    let connected = submit(
        &mut browser,
        &approval,
        &[("action", "connect"), ("ticket", fresh)],
    )
    .await?
    .expect_status(303);
    assert!(connected.header("location") == Some(LOGIN));
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());

    let sign_in = begin(&server, &mut browser).await?;
    assert!(sign_in.text()?.contains(r#"name="action" value="login""#));
    let ticket = attribute(sign_in.text()?, "name=\"ticket\" value=\"");
    submit(
        &mut browser,
        &sign_in,
        &[("action", "login"), ("ticket", ticket)],
    )
    .await?
    .expect_status(303);
    assert_eq!(browser.get(SESSION).await?.json()?["user"], json!(owner));
    app.close().await;
    Ok(())
}
