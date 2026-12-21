//! Mailbox ownership selects an existing account. Only a full local staff
//! login can carry the proposal into an authenticated browser session.
use super::{
    Accounts, Application, CONFIRM, Client, Error, Mock, PENDING, Result, SESSION, Value,
    authorize, callback, json, proof, start, token,
};
use crate::auth::{Auth, RecoveryCodes};
use std::time::{SystemTime, UNIX_EPOCH};
use totp_rs::Totp;

const EMAIL: &str = "organizer@example.test";
const LOGIN: &str = "/api/auth/login/";

async fn enroll(auth: &Auth, id: i64) -> Result<(Totp, RecoveryCodes)> {
    let setup = auth.begin_staff_mfa(id).await?;
    let device = Totp::from_url(setup.provisioning_uri()?).map_err(|_| Error::Internal)?;
    let backup = auth
        .confirm_staff_mfa(setup, &device.generate_current().to_string())
        .await?;
    Ok((device, backup))
}

async fn propose(server: &Mock, app: &Application, browser: &mut Client) -> Result<Value> {
    let path = authorize(server, browser, "login").await?;
    callback(browser, &path, PENDING).await?;
    let hint = browser.get(PENDING).await?.expect_status(200).json()?;
    assert_eq!(hint["action"], "email");
    assert_eq!(hint["email"], EMAIL);
    browser
        .post_json(
            CONFIRM,
            json!({"action":"email","ticket":hint["ticket"],"email":EMAIL}),
        )
        .await?
        .expect_status(202);
    let mail = app.auth()?.take_mail().unwrap();
    assert_eq!(mail.to, EMAIL);
    browser
        .post_json("/api/auth/github/verify/", json!({"token":mail.token}))
        .await?
        .expect_status(204);
    let pending = browser.get(PENDING).await?.expect_status(200).json()?;
    assert_eq!(pending["action"], "connect");
    assert!(pending.get("username").is_none() && pending.get("email").is_none());
    Ok(json!({"action":"connect","ticket":pending["ticket"]}))
}

async fn still_unlinked(browser: &mut Client) -> Result<()> {
    let methods = browser
        .get("/api/auth/methods/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(methods["providers"][0]["slug"], "github");
    assert_eq!(methods["providers"][0]["linked"], false);
    Ok(())
}

#[tokio::test]
async fn existing_social_staff_can_prepare_a_password_before_mfa_is_installed() -> Result<()> {
    staff_transition(None).await
}

#[tokio::test]
#[ignore = "use ./db test with an isolated database"]
async fn isolated_staff_transition() -> Result<()> {
    staff_transition(Some(&super::isolated::database_url()?)).await
}

async fn staff_transition(database: Option<&str>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let accounts = server.enable(Accounts::username().social_signup());
    let previous = super::start_on(root.path(), accounts.clone(), false, database).await?;
    let mut browser = previous.client();
    let path = authorize(&server, &mut browser, "login").await?;
    callback(&mut browser, &path, PENDING).await?;
    let pending = browser.get(PENDING).await?.expect_status(200).json()?;
    browser
        .post_json(
            CONFIRM,
            json!({"action":"signup","ticket":pending["ticket"],"username":"Guide"}),
        )
        .await?
        .expect_status(201);
    let actor = previous.auth()?.find_user("Guide").await?;
    previous.auth()?.set_staff(actor.id, true).await?;

    let next = crate::App::new("Festival")
        .origin(super::ORIGIN)
        .accounts(accounts.staff_mfa("Festival", crate::auth::random_bytes()?, 900))
        .api_only();
    let next = match database {
        Some(url) => next.database_url(url),
        None => next,
    }
    .project(root.path())?;
    next.migrations().make()?.unwrap();
    assert!(matches!(next.migration_command("apply").await,
        Err(Error::Schema(message)) if message.contains("local password")));
    assert!(next.migration_command("status").await?.contains("pending"));

    // The earlier app can still complete a provider login. The credential
    // change needs a separate proof from this newly authenticated browser.
    let mut browser = previous.client();
    let login = proof(&server, &mut browser, "login").await?;
    browser.post_json(CONFIRM, login).await?.expect_status(200);
    let confirm = proof(&server, &mut browser, "reauth").await?;
    browser
        .post_json(CONFIRM, confirm)
        .await?
        .expect_status(204);
    let password = token()?;
    browser
        .post_json(
            "/api/auth/password/set/",
            json!({"password":password,"password_confirm":password}),
        )
        .await?
        .expect_status(204);
    previous.close().await;

    next.migration_command("apply").await?;
    let upgraded = next.start().await?;
    let (_, backup) = enroll(upgraded.auth()?, actor.id).await?;
    let login = upgraded
        .client()
        .post_json(
            LOGIN,
            json!({
                "username":"Guide", "password":password,"factor":backup.codes()[0]
            }),
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(login["user"], json!(actor));
    upgraded.close().await;
    Ok(())
}

#[tokio::test]
async fn staff_connection_requires_mfa_and_explicit_approval_after_session_rotation() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    server.expect_email_scope(true);
    server.email_response(Some(
        json!([{"email":EMAIL,"verified":true,"primary":true}]),
    ));
    let accounts = Accounts::email()
        .social_signup()
        .local_mailbox()
        .verification_url("/verify/")
        .staff_mfa("Festival", crate::auth::random_bytes()?, 900);
    let app = start(root.path(), server.enable(accounts), false).await?;
    let auth = app.auth()?;
    let password = token()?;
    let owner = auth.create_user("Organizer", &password).await?;
    auth.set_verified_email(owner.id, EMAIL).await?;
    auth.set_staff(owner.id, true).await?;
    let (_, backup) = enroll(auth, owner.id).await?;
    let login = |factor: &str| json!({"email":EMAIL,"password":password,"factor":factor});

    let mut lost = app.client();
    let abandoned = propose(&server, &app, &mut lost).await?;
    lost.post_json(
        CONFIRM,
        json!({"action":"signup","ticket":abandoned["ticket"]}),
    )
    .await?
    .expect_status(422);
    let error = lost
        .post_json(LOGIN, json!({"email":EMAIL,"password":password}))
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(error["errors"][0]["code"], "invalid_factor");
    assert!(lost.get(SESSION).await?.json()?["user"].is_null());
    lost.post_json(CONFIRM, abandoned.clone())
        .await?
        .expect_status(401);

    // Recovery retires the lost device and changes the credential generation.
    // This browser can sign in, but must start a new provider authorization.
    lost.post_json(LOGIN, login(&backup.codes()[0]))
        .await?
        .expect_status(200);
    lost.get(PENDING).await?.expect_status(422);
    lost.post_json(CONFIRM, abandoned).await?.expect_status(422);
    still_unlinked(&mut lost).await?;

    let (device, _codes) = enroll(auth, owner.id).await?;
    let mut browser = app.client();
    let before_login = propose(&server, &app, &mut browser).await?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // Use the next accepted step without waiting for a clock boundary.
    let fresh = device.generate(now + 30).to_string();
    let signed = browser
        .post_json(LOGIN, login(&fresh))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(signed["user"], json!(owner));
    let current = browser.get(PENDING).await?.expect_status(200).json()?;
    assert_eq!(current["action"], "connect");
    assert!(current["ticket"].is_string() && current["ticket"] != before_login["ticket"]);
    browser
        .post_json(CONFIRM, before_login)
        .await?
        .expect_status(422);
    still_unlinked(&mut browser).await?;
    browser
        .post_json(
            CONFIRM,
            json!({"action":"connect","ticket":current["ticket"]}),
        )
        .await?
        .expect_status(204);
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());

    let linked = proof(&server, &mut browser, "login").await?;
    let denied = browser
        .post_json(CONFIRM, linked)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(denied["errors"][0]["code"], "github_local_mfa");
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());
    app.close().await;
    Ok(())
}
