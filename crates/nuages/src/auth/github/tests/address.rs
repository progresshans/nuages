//! A passwordless address change is approved in the initiating browser.
//! A mailbox link by itself, even with another session for the same user,
//! does not grant that approval.
use super::{
    Accounts, Application, Client, Mock, ORIGIN, Result, SESSION, json,
    pages::{HTML_CONFIRM, LOGIN, attribute, begin, submit},
    start, token,
};

const CHANGE: &str = "/auth/email/change/";
const CONFIRM: &str = "/auth/email/confirm/";
const METHODS: &str = "/api/auth/methods/";
const ORIGINAL: &str = "first@example.test";
const NEXT: &str = "second@example.test";
const PASSWORD_FIELD: &str = r#"name="password""#;

async fn enroll(app: &Application, server: &Mock, browser: &mut Client) -> Result<()> {
    let page = begin(server, browser).await?;
    let ticket = attribute(page.text()?, r#"name="ticket" value=""#);
    submit(
        browser,
        &page,
        &[("action", "email"), ("ticket", ticket), ("email", ORIGINAL)],
    )
    .await?
    .expect_status(202);
    let mail = app.auth()?.take_mail().unwrap();
    let verify = browser
        .get(mail.url().strip_prefix(ORIGIN).unwrap())
        .await?
        .expect_status(200);
    submit(browser, &verify, &[("token", &mail.token)])
        .await?
        .expect_status(303);
    let signup = browser.get(HTML_CONFIRM).await?.expect_status(200);
    let ticket = attribute(signup.text()?, r#"name="ticket" value=""#);
    submit(
        browser,
        &signup,
        &[
            ("action", "signup"),
            ("ticket", ticket),
            ("username", "Guest"),
        ],
    )
    .await?
    .expect_status(201);
    let methods = browser.get(METHODS).await?.expect_status(200).json()?;
    assert!(methods["has_password"] == false && methods["recent"] == true);
    assert_eq!(methods["verified_email"], ORIGINAL);
    Ok(())
}

async fn sign_in(server: &Mock, browser: &mut Client) -> Result<()> {
    let page = begin(server, browser).await?;
    assert!(page.text()?.contains(r#"name="action" value="login""#));
    let ticket = attribute(page.text()?, r#"name="ticket" value=""#);
    submit(browser, &page, &[("action", "login"), ("ticket", ticket)])
        .await?
        .expect_status(303);
    assert_eq!(
        browser.get(SESSION).await?.json()?["user"]["username"],
        "Guest"
    );
    Ok(())
}

#[tokio::test]
async fn email_change_needs_the_initiating_browser_or_a_password() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    server.expect_email_scope(true);
    server.email_response(Some(
        json!([{"email":ORIGINAL,"primary":true,"verified":true}]),
    ));
    let accounts = Accounts::email().local_mailbox().social_signup();
    let app = start(root.path(), server.enable(accounts), true).await?;
    let mut browser = app.client();
    enroll(&app, &server, &mut browser).await?;

    let change = browser.get(CHANGE).await?.expect_status(200);
    assert!(!change.text()?.contains(PASSWORD_FIELD));
    submit(&mut browser, &change, &[("email", NEXT)])
        .await?
        .expect_status(202);
    let mail = app.auth()?.take_mail().unwrap();
    assert!(mail.is_verification() && mail.to == NEXT);
    let link = mail.url();
    let path = link.strip_prefix(ORIGIN).unwrap();
    assert!(path.starts_with("/auth/email/confirm/?token="));

    let mut other = app.client();
    for signed_in in [false, true] {
        if signed_in {
            sign_in(&server, &mut other).await?;
        }
        let denied = other.get(path).await?;
        assert!(matches!(denied.status(), 401 | 403 | 422));
        assert!(!denied.text()?.contains(&mail.token));
        let denied = other.post_form(CONFIRM, &[("token", &mail.token)]).await?;
        assert!(matches!(denied.status(), 401 | 403 | 422));
    }
    assert_eq!(
        other.get(METHODS).await?.json()?["verified_email"],
        ORIGINAL
    );

    let confirm = browser.get(path).await?.expect_status(200);
    assert!(!confirm.text()?.contains(PASSWORD_FIELD));
    let secret = attribute(confirm.text()?, r#"name="token" value=""#);
    assert!(secret == mail.token);
    let done = submit(&mut browser, &confirm, &[("token", secret)])
        .await?
        .expect_status(303);
    assert!(done.header("location") == Some(LOGIN));
    assert!(other.get(SESSION).await?.json()?["user"].is_null());

    sign_in(&server, &mut browser).await?;
    let methods = browser.get(METHODS).await?.expect_status(200).json()?;
    assert_eq!(methods["verified_email"], NEXT);
    assert!(methods["has_password"] == false && methods["recent"] == false);
    let page = browser.get("/auth/methods/").await?.expect_status(200);
    assert!(page.text()?.contains(NEXT) && !page.text()?.contains(ORIGINAL));
    let stale = browser
        .post_form(CHANGE, &[("email", "third@example.test")])
        .await?;
    assert!(matches!(stale.status(), 403 | 422));
    assert!(app.auth()?.take_mail().is_none());

    check_password_account(&app).await?;
    app.close().await;
    Ok(())
}

async fn check_password_account(app: &Application) -> Result<()> {
    let password = token()?;
    let local = app.auth()?.create_user("Local", &password).await?;
    let email = ("email", "local@example.test");
    let pass = ("password", password.as_str());
    app.auth()?.set_verified_email(local.id, email.1).await?;
    let mut browser = app.client();
    let login = browser.get(LOGIN).await?.expect_status(200);
    submit(&mut browser, &login, &[email, pass])
        .await?
        .expect_status(303);
    let change = browser.get(CHANGE).await?.expect_status(200);
    assert!(change.text()?.contains(PASSWORD_FIELD));
    let new_email = ("email", "changed@example.test");
    submit(&mut browser, &change, &[new_email])
        .await?
        .expect_status(422);
    assert!(app.auth()?.take_mail().is_none());
    submit(&mut browser, &change, &[new_email, pass])
        .await?
        .expect_status(202);
    let mail = app.auth()?.take_mail().unwrap();
    let confirm = browser
        .get(mail.url().strip_prefix(ORIGIN).unwrap())
        .await?
        .expect_status(200);
    assert!(confirm.text()?.contains(PASSWORD_FIELD));
    let proof = ("token", mail.token.as_str());
    submit(&mut browser, &confirm, &[proof])
        .await?
        .expect_status(422);
    submit(&mut browser, &confirm, &[proof, pass])
        .await?
        .expect_status(303);
    Ok(())
}
