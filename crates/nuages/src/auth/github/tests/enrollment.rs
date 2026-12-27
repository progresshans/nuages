//! A GitHub email is a suggestion. Only Nuages' own browser-bound
//! verification can bind a mailbox in email-login mode.
use super::*;

mod profile;

async fn begin(server: &Mock, c: &mut Client) -> Result<Value> {
    let path = authorize(server, c, "login").await?;
    callback(c, &path, PENDING).await?;
    c.get(PENDING).await?.expect_status(200).json()
}

#[tokio::test]
async fn username_signup_uses_no_extra_scope_or_profile_email() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let app = start(
        dir.path(),
        server.enable(Accounts::username().social_signup()),
        false,
    )
    .await?;
    let mut guest = app.client();
    let proof = begin(&server, &mut guest).await?;
    assert_eq!(proof["action"], "signup");
    assert!(proof.get("email").is_none());
    let issued = guest
        .post_json(CONFIRM, json!({"action":"signup","ticket":proof["ticket"]}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(issued["user"]["username"], proof["username"]);
    assert!(issued["recovery_key"].is_string());
    assert_eq!(server.email_requests(), 0);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn verified_primary_email_still_needs_our_mailbox_proof() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let accounts = Accounts::email()
        .social_signup()
        .local_mailbox()
        .verification_url("/verify/")
        .reset_url("/recover/");
    let app = start(dir.path(), server.enable(accounts), false).await?;

    // An existing user adding a login method requests no email scope,
    // even on the site that requires verified email at signup.
    let password = token()?;
    let owner = app.auth()?.create_user("Member", &password).await?;
    app.auth()?
        .set_verified_email(owner.id, "member@example.test")
        .await?;
    let mut member = app.client();
    member
        .post_json(
            "/api/auth/login/",
            json!({"email":"member@example.test","password":password}),
        )
        .await?
        .expect_status(200);
    proof(&server, &mut member, "link").await?;
    assert_eq!(server.email_requests(), 0);

    server.expect_email_scope(true);
    let mut guest = app.client();
    let invalid = json!([
        {"email":"other@example.test","verified":true,"primary":false},
        {"email":"pending@example.test","verified":false,"primary":true}
    ]);
    for response in [None, Some(invalid)] {
        server.email_response(response);
        let step = begin(&server, &mut guest).await?;
        assert_eq!(step["action"], "email");
        // In particular, do not fall back to the public /user email.
        assert!(step.get("email").is_none());
    }
    let address = "mailbox@example.test";
    server.email_response(Some(json!([
        {"email":"other@example.test","verified":true,"primary":false},
        {"email":address,"verified":true,"primary":true}
    ])));
    let step = begin(&server, &mut guest).await?;
    assert_eq!(server.email_requests(), 3);
    assert_eq!(step["action"], "email");
    assert_eq!(step["email"], address);
    assert!(app.auth()?.take_mail().is_none());
    guest
        .post_json(
            CONFIRM,
            json!({"action":"email","email":address,"ticket":step["ticket"]}),
        )
        .await?
        .expect_status(202);
    let mail = app.auth()?.take_mail().unwrap();
    assert_eq!(mail.to, address);
    let verification = json!({"token":mail.token});
    let verify = "/api/auth/github/verify/";
    app.client()
        .post_json(verify, verification.clone())
        .await?
        .expect_status(422);
    guest
        .post_json(verify, verification.clone())
        .await?
        .expect_status(204);
    guest
        .post_json(verify, verification)
        .await?
        .expect_status(422);
    let fresh = guest.get(PENDING).await?.expect_status(200).json()?;
    assert_eq!(fresh["action"], "signup");
    let registered = guest
        .post_json(
            CONFIRM,
            json!({
                "action":"signup","ticket":fresh["ticket"],"username":"Visitor"
            }),
        )
        .await?
        .expect_status(201)
        .json()?;

    // The browser cannot identify the returning subject before authorization.
    // Once /user supplies its id, a login needs no further profile request.
    let reads = server.email_requests();
    server.email_response(None);
    let mut returning = app.client();
    let login = proof(&server, &mut returning, "login").await?;
    let signed = returning
        .post_json(CONFIRM, login)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(signed["user"], registered["user"]);
    assert_eq!(server.email_requests(), reads);

    // Same public handle and email, but a different subject is unlinked.
    server.subject(320);
    let step = begin(&server, &mut app.client()).await?;
    assert_eq!(step["action"], "email");
    assert!(step.get("email").is_none());
    assert_eq!(server.email_requests(), reads + 1);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn validation_and_required_audit_precede_publication_of_any_account() -> Result<()> {
    use crate::{Form, Input};
    let dir = tempfile::tempdir()?;
    let server = Mock::new().await?;
    assert!(Accounts::username().social_signup().validate().is_err());
    assert!(
        server
            .enable(Accounts::email().social_signup())
            .validate()
            .is_err()
    );
    assert!(
        server
            .accounts()
            .social_signup_form(Form::new().field(Input::text("ticket")))
            .validate()
            .is_err()
    );
    let form = Form::new()
        .field(Input::boolean("terms").required())
        .validate_with(|v| {
            if v.boolean("terms")? {
                Ok(())
            } else {
                Err(Error::field("terms", "required"))
            }
        });
    let accounts = server.enable(Accounts::username().social_signup_form(form));
    let app = start(dir.path(), accounts, false).await?;
    let mut guest = app.client();
    let step = begin(&server, &mut guest).await?;
    let request =
        json!({"action":"signup","ticket":step["ticket"],"username":"Visitor","terms":true});
    for (name, value) in [
        ("terms", json!(false)),
        ("staff", json!(true)),
        ("email", json!("new@example.test")),
    ] {
        let mut invalid = request.clone();
        invalid[name] = value;
        guest.post_json(CONFIRM, invalid).await?.expect_status(422);
    }
    let db = app.auth()?.pool.sqlite();
    sqlx::query(
        "CREATE TRIGGER deny_key BEFORE INSERT ON nuages_account_audit
        WHEN NEW.action='recovery_key.issued' BEGIN SELECT RAISE(ABORT,'audit unavailable'); END",
    )
    .execute(db)
    .await?;
    assert!(guest.post_json(CONFIRM, request.clone()).await?.status() >= 500);
    assert!(matches!(
        app.auth()?.find_user("Visitor").await,
        Err(Error::NotFound)
    ));
    assert!(guest.get(SESSION).await?.json()?["user"].is_null());
    sqlx::query("DROP TRIGGER deny_key").execute(db).await?;
    let created = guest
        .post_json(CONFIRM, request)
        .await?
        .expect_status(201)
        .json()?;
    assert!(created.get("terms").is_none() && created["user"].get("terms").is_none());
    assert_eq!(created["user"]["username"], "Visitor");
    Ok(())
}

#[tokio::test]
async fn social_verification_supersedes_local_signup_without_inheriting_its_password() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let app = start(
        dir.path(),
        server.enable(
            Accounts::email()
                .signup()
                .social_signup()
                .local_mailbox()
                .verification_url("/verify/"),
        ),
        false,
    )
    .await?;
    server.expect_email_scope(true);
    let address = "member@example.test";
    let password = token()?;
    let auth = app.auth()?;
    auth.request_email_signup("Other", address, &password, &password)
        .await?;
    let local = auth.take_mail().unwrap();
    let mut c = app.client();
    let mut step = begin(&server, &mut c).await?;
    let mut sent = Vec::new();
    for target in ["previous@example.test", address] {
        c.post_json(
            CONFIRM,
            json!({"action":"email","ticket":step["ticket"],"email":target}),
        )
        .await?
        .expect_status(202);
        let mail = auth.take_mail().unwrap();
        assert!(mail.url().ends_with("&provider=github"));
        sent.push(json!({"token":mail.token}));
        step = c.get(PENDING).await?.json()?;
    }
    let verify = "/api/auth/github/verify/";
    c.post_json(verify, sent[0].clone())
        .await?
        .expect_status(422);
    c.post_json(verify, sent[1].clone())
        .await?
        .expect_status(204);
    step = c.get(PENDING).await?.json()?;
    c.post_json(
        CONFIRM,
        json!({"action":"signup","ticket":step["ticket"],"username":"Visitor"}),
    )
    .await?
    .expect_status(201);
    assert!(auth.confirm_email(&local.token, &password).await.is_err());
    assert!(matches!(
        auth.find_user("Other").await,
        Err(Error::NotFound)
    ));
    app.client()
        .post_json(
            "/api/auth/login/",
            json!({"email":address,"password":password}),
        )
        .await?
        .expect_status(422);
    Ok(())
}

#[tokio::test]
async fn mailer_keeps_the_social_provider_and_initiating_browser_bound_to_the_link() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let inbox = crate::mail::Mailer::local();
    let accounts = Accounts::email()
        .social_signup()
        .mailer(inbox.clone())
        .verification_url("/verify/");
    let app = start(dir.path(), server.enable(accounts), false).await?;
    server.expect_email_scope(true);
    let mut guest = app.client();
    let mut step = begin(&server, &mut guest).await?;
    let mut proofs = vec![];
    for email in ["first@example.test", "second@example.test"] {
        guest
            .post_json(
                CONFIRM,
                json!({"action":"email","email":email,"ticket":step["ticket"]}),
            )
            .await?
            .expect_status(202);
        let mail = inbox.take().unwrap();
        assert!(app.auth()?.take_mail().is_none());
        assert_eq!(mail.to(), email);
        let secret = mail
            .text()
            .lines()
            .find_map(|line| {
                line.strip_prefix(&format!("{ORIGIN}/verify/?token="))?
                    .strip_suffix("&provider=github")
            })
            .expect("provider and app origin");
        proofs.push(json!({"token":secret}));
        step = guest.get(PENDING).await?.json()?;
    }
    let verify = "/api/auth/github/verify/";
    guest
        .post_json(verify, proofs[0].clone())
        .await?
        .expect_status(422);
    app.client()
        .post_json(verify, proofs[1].clone())
        .await?
        .expect_status(422);
    guest
        .post_json(verify, proofs[1].clone())
        .await?
        .expect_status(204);
    app.close().await;
    Ok(())
}
