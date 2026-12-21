//! New and returning users go through the same provider callback. A verified
//! contact can select a connect flow, but cannot authenticate its local owner.
use super::*;
use crate::Error;

pub(super) async fn pending(server: &Mock, browser: &mut Client) -> Result<Value> {
    browser
        .get(&server.api("pending"))
        .await?
        .expect_status(200)
        .json()
}

pub(super) async fn begin(server: &Mock, browser: &mut Client, reply: Reply) -> Result<Value> {
    let path = server.begin(browser, "login", reply).await?;
    callback(browser, &path, &server.api("pending")).await?;
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());
    pending(server, browser).await
}

pub(super) fn signup(proof: &Value, name: &str) -> Value {
    assert_eq!(proof["action"], "signup");
    assert!(proof["ticket"].is_string());
    json!({"action":"signup","ticket":proof["ticket"],"username":name})
}

pub(super) async fn verify(
    app: &Application,
    server: &Mock,
    browser: &mut Client,
    proof: &Value,
    email: &str,
) -> Result<Value> {
    assert_eq!(proof["action"], "email");
    browser
        .post_json(
            &server.api("confirm"),
            json!({"action":"email","ticket":proof["ticket"],"email":email}),
        )
        .await?
        .expect_status(202);
    let mail = app.auth()?.take_mail().unwrap();
    assert!(mail.is_verification());
    assert_eq!(mail.to, email);
    let verify = server.api("verify");
    let token = json!({"token":mail.token});
    app.client()
        .post_json(&verify, token.clone())
        .await?
        .expect_status(422);
    browser
        .post_json(&verify, token.clone())
        .await?
        .expect_status(204);
    browser.post_json(&verify, token).await?.expect_status(422);
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());
    pending(server, browser).await
}

async fn connect(
    server: &Mock,
    app: &Application,
    owner: &crate::auth::Actor,
    password: &str,
) -> Result<()> {
    let mut browser = app.client();
    // Even a signed email_verified and hd cannot turn Microsoft into a
    // Google Workspace authority. Both providers assert the same address.
    let mut proof = begin(
        server,
        &mut browser,
        Reply::Claims(json!({
            "email":DISPLAY, "email_verified":true, "hd":"example.test"
        })),
    )
    .await?;
    if server.provider.tenant.is_some() {
        proof = verify(app, server, &mut browser, &proof, DISPLAY).await?;
    }
    assert_eq!(proof["action"], "connect");
    assert!(app.auth()?.take_mail().is_none());
    let path = server.api("confirm");
    let guessed = json!({"action":"connect","ticket":token()?});
    let refused = browser.post_json(&path, guessed).await?;
    assert!(matches!(refused.status(), 401 | 422));

    let credentials = json!({"email":DISPLAY,"password":password});
    browser
        .post_json("/api/auth/login/", credentials.clone())
        .await?
        .expect_status(200);
    let current = pending(server, &mut browser).await?;
    assert_eq!(current["action"], "connect");
    assert!(current["ticket"].is_string() && current["ticket"] != proof["ticket"]);
    let confirm = json!({"action":"connect","ticket":current["ticket"]});
    // Even another browser authenticated as the right account lacks this intent.
    let mut other = app.client();
    other
        .post_json("/api/auth/login/", credentials)
        .await?
        .expect_status(200);
    other
        .post_json(&path, confirm.clone())
        .await?
        .expect_status(422);
    browser.post_json(&path, confirm).await?.expect_status(204);
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());
    assert!(other.get(SESSION).await?.json()?["user"].is_null());
    assert_eq!(server.login(&mut app.client()).await?, json!(owner));
    Ok(())
}

async fn verified_signup(server: &Mock, app: &Application, existing: i64) -> Result<()> {
    let mut c = app.client();
    let email = format!("{}@example.test", server.provider.slug);
    let hint = begin(
        server,
        &mut c,
        Reply::Claims(json!({
            "sub":"separate", "email":email, "email_verified":true
        })),
    )
    .await?;
    assert_eq!(hint["email"], email);
    let proof = verify(app, server, &mut c, &hint, &email).await?;
    let path = server.api("confirm");
    let name = format!("new-{}", server.provider.slug);
    let request = signup(&proof, &name);
    let mut tampered = request.clone();
    tampered["email"] = DISPLAY.into();
    let result = c.post_json(&path, tampered).await?;
    assert!(matches!(result.status(), 400 | 403 | 422));
    assert!(matches!(
        app.auth()?.find_user(&name).await,
        Err(Error::NotFound)
    ));
    let old = c.csrf().await?;
    let created = c
        .post_json(&path, request.clone())
        .await?
        .expect_status(201)
        .json()?;
    assert!(created["csrf"].is_string() && created["csrf"] != old);
    assert!(
        created["recovery_key"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
    let user = app.auth()?.find_user(&name).await?;
    assert!(!user.is_staff());
    assert_eq!(created["user"], json!(user));
    let session = c.get(SESSION).await?.json()?;
    assert_eq!(session["user"], created["user"]);
    assert!(session.get("recovery_key").is_none());
    c.post_json(&path, request).await?.expect_status(422);
    assert!(matches!(
        app.auth()?
            .set_verified_email(existing, &email.to_ascii_uppercase())
            .await,
        Err(Error::Duplicate)
    ));
    // Passwordless users can verify a replacement address without setting
    // a password. Only their authenticated browser can complete the change.
    let next = format!("new-{email}");
    c.post_json("/api/auth/email/change/", json!({"email":next}))
        .await?
        .expect_status(202);
    let mail = app.auth()?.take_mail().unwrap();
    assert_eq!(mail.to, next);
    let request = json!({"token":mail.token});
    let confirm = "/api/auth/email/confirm/";
    app.client()
        .post_json(confirm, request.clone())
        .await?
        .expect_status(422);
    c.post_json(confirm, request.clone())
        .await?
        .expect_status(204);
    c.post_json(confirm, request).await?.expect_status(422);
    assert!(c.get(SESSION).await?.json()?["user"].is_null());
    Ok(())
}

async fn enrollment(database: Option<&str>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut accounts = Accounts::email()
        .social_signup()
        .local_mailbox()
        .verification_url("/verify/")
        .reset_url("/recover/");
    let mut servers = Vec::new();
    for &provider in PROVIDERS {
        let server = Mock::new(provider).await?;
        accounts = server.enable(accounts);
        servers.push(server);
    }
    let app = start(dir.path(), accounts, database, false).await?;
    let password = token()?;
    let owner = app.auth()?.create_user("Owner", &password).await?;
    app.auth()?.set_verified_email(owner.id, DISPLAY).await?;
    for server in &servers {
        connect(server, &app, &owner, &password).await?;
        verified_signup(server, &app, owner.id).await?;
        if server.provider.slug == "google" {
            #[cfg(feature = "google")]
            if database.is_some() {
                super::management::exercise(&app, server).await?;
            }
            let gmail = format!("user{}@gmail.com", &token()?[..16]);
            for claims in [
                json!({"sub":"unverified","email":gmail,"email_verified":false}),
                json!({"sub":"alias","email":"alias@example.test","hd":"elsewhere.test"}),
            ] {
                let step = begin(server, &mut app.client(), Reply::Claims(claims)).await?;
                assert_eq!(step["action"], "email");
            }
            race(
                &app,
                server,
                json!({"sub":"gmail-a","email":gmail}),
                json!({"sub":"gmail-b","email":gmail.to_ascii_uppercase()}),
            )
            .await?;
        } else {
            let hint = begin(
                server,
                &mut app.client(),
                Reply::Claims(json!({
                    "sub":"no-mail","email":null,"preferred_username":DISPLAY
                })),
            )
            .await?;
            assert_eq!(hint["action"], "email");
            assert!(hint.get("email").is_none());
        }
    }
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn signup_and_connect() -> Result<()> {
    enrollment(None).await
}

#[tokio::test]
#[ignore = "use ./db test with a fresh database"]
async fn isolated_signup() -> Result<()> {
    enrollment(Some(&isolated::database_url()?)).await
}

// Two browsers may have passed provider verification before either POSTs.
// Check both lookups so a failed link cannot strand a new local account.
async fn race(app: &Application, server: &Mock, a: Value, b: Value) -> Result<()> {
    let mut first = app.client();
    let mut second = app.client();
    let left = begin(server, &mut first, Reply::Claims(a)).await?;
    let right = begin(server, &mut second, Reply::Claims(b)).await?;
    let path = server.api("confirm");
    let one = signup(&left, "FirstChoice");
    let two = signup(&right, "SecondChoice");
    app.client()
        .post_json(&path, one.clone())
        .await?
        .expect_status(422);
    let (a, b) = tokio::join!(first.post_json(&path, one), second.post_json(&path, two));
    let (a, b) = (a?, b?);
    let (winner, loser, chosen, unused, mut rejected) = if a.status() == 201 {
        (a, b, "FirstChoice", "SecondChoice", second)
    } else {
        (b, a, "SecondChoice", "FirstChoice", first)
    };
    let user = winner.expect_status(201).json()?;
    assert_eq!(user["user"]["username"], chosen);
    assert!(
        matches!(loser.status(), 409 | 422),
        "unexpected conflict status {}",
        loser.status()
    );
    assert!(rejected.get(SESSION).await?.json()?["user"].is_null());
    assert_eq!(json!(app.auth()?.find_user(chosen).await?), user["user"]);
    assert!(matches!(
        app.auth()?.find_user(unused).await,
        Err(Error::NotFound)
    ));
    Ok(())
}

#[tokio::test]
async fn username_mode_needs_no_email_and_one_subject_cannot_create_two_accounts() -> Result<()> {
    for &provider in PROVIDERS {
        let dir = tempfile::tempdir()?;
        let server = Mock::new(provider).await?;
        let accounts = server.enable(Accounts::username().social_signup());
        let app = start(dir.path(), accounts, None, false).await?;
        app.client()
            .post_json("/api/auth/signup/", json!({}))
            .await?
            .expect_status(404);
        let claims = json!({"email":null,"email_verified":null,"preferred_username":DISPLAY});
        race(&app, &server, claims.clone(), claims).await?;
        let user = server.login(&mut app.client()).await?;
        assert!(matches!(
            user["username"].as_str(),
            Some("FirstChoice" | "SecondChoice")
        ));
        app.close().await;
    }
    Ok(())
}
