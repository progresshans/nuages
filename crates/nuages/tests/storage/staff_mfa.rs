//! A real change of login policy on one existing site. No test credential
//! from another installation or notification is used here.
use nuages::prelude::*;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};
use totp_rs::Totp;

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn fresh() -> Result<()> {
    exercise(None).await
}
#[tokio::test]
#[ignore = "requires an isolated database via ./db"]
async fn isolated() -> Result<()> {
    exercise(Some(super::isolated::database_url()?)).await
}

const PATH: &str = "/api/auth/login/";
async fn exercise(url: Option<String>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site = |policy| {
        let app = App::new("Desk").accounts(policy);
        #[cfg(feature = "html")]
        let app = app
            .route(Route::page("desk", "/desk/", |ctx: Context| async move {
                ctx.template("desk.html", json!({}))
            }))
            .template("desk.html", "Desk");
        let app = if let Some(url) = url.as_deref() {
            app.database_url(url)
        } else {
            app
        };
        #[cfg(not(feature = "html"))]
        let app = app.api_only();
        app.project(dir.path())
    };
    let previous = site(Accounts::username())?;
    previous.migrations().make()?;
    previous.migration_command("apply").await?;
    let app = previous.start().await?;
    let auth = app.auth()?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let member = auth.create_user("member", &password).await?;
    let actor = auth.create_user("desk", &password).await?;
    auth.set_staff(actor.id, true).await?;
    let guest = auth.session(None).await?;
    let old = auth.login(&guest, "desk", &password).await?;
    app.close().await;

    let project = site(
        Accounts::username()
            .login_failure_limit(40, 60)
            .account_action_limit(40, 60)
            .staff_mfa("Desk", [71; 32], 900),
    )?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let spec = project.describe();
    let body = &spec["paths"][PATH]["post"]["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(body["properties"]["factor"]["writeOnly"], true);
    assert!(
        !body["required"]
            .as_array()
            .unwrap()
            .contains(&json!("factor"))
    );
    let app = project.start().await?;
    let auth = app.auth()?;
    assert!(auth.existing_session(old.token()).await?.is_none());
    assert!(auth.begin_staff_mfa(member.id).await.is_err());
    let mut user = app.client();
    user.post_json(PATH, json!({"username":"member","password":password}))
        .await?
        .expect_status(200);
    let local = auth.session(None).await?;
    assert!(auth.login(&local, "desk", &password).await.is_err());
    let pending = auth.begin_staff_mfa(actor.id).await?;
    let old_pending = auth.begin_staff_mfa(actor.id).await?;
    let otp = Totp::from_url(pending.provisioning_uri()?).map_err(|_| Error::Internal)?;
    assert_eq!(otp.secret().to_base32(), pending.secret_base32());
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    // Enroll with one time step and sign in with the next. Avoid straddling
    // the end of the allowed negotiation window on slower server databases.
    let remaining = 30 - now() % 30;
    if remaining <= 2 {
        tokio::time::sleep(std::time::Duration::from_secs(remaining)).await;
    }
    let clock = now();
    let used = otp.generate(clock - 30).to_string();
    let backup = auth.confirm_staff_mfa(pending, &used).await?;
    assert!(auth.confirm_staff_mfa(old_pending, &used).await.is_err());
    assert!(auth.existing_session(local.token()).await?.is_some());
    let mut first = app.client();
    let mut other = app.client();
    let login = |factor: &str| json!({"username":"desk","password":password,"factor":factor});
    first
        .post_json(PATH, login(&used))
        .await?
        .expect_status(422);
    let code = otp.generate(clock).to_string();
    let (a, b) = tokio::join!(
        first.post_json(PATH, login(&code)),
        other.post_json(PATH, login(&code))
    );
    let mut statuses = [a?.status(), b?.status()];
    statuses.sort();
    assert_eq!(statuses, [200, 422]);
    let result = |value: &serde_json::Value| value["user"]["username"] == "desk";
    let first_ok = result(&first.get("/api/session/").await?.json()?);
    let second_ok = result(&other.get("/api/session/").await?.json()?);
    assert_ne!(first_ok, second_ok);
    let mut recovery = app.client();
    let mut retry = app.client();
    let one = &backup.codes()[0];
    let (a, b) = tokio::join!(
        recovery.post_json(PATH, login(one)),
        retry.post_json(PATH, login(one))
    );
    let mut statuses = [a?.status(), b?.status()];
    statuses.sort();
    assert_eq!(statuses, [200, 422]);
    for client in [&mut first, &mut other] {
        assert!(!result(&client.get("/api/session/").await?.json()?));
    }
    // A lost device is retired. A fresh valid code from it is not accepted.
    first
        .post_json(PATH, login(&otp.generate(now() + 30).to_string()))
        .await?
        .expect_status(422);
    first.post_json(PATH, login(one)).await?.expect_status(422);
    #[cfg(feature = "html")]
    {
        let page = first.get("/auth/login/").await?.expect_status(200);
        assert!(page.text()?.contains("name=\"factor\""));
        let submit = |factor| {
            [
                ("username", "desk"),
                ("password", password.as_str()),
                ("factor", factor),
            ]
        };
        let bad = first
            .post_form("/auth/login/", &submit("private-sentinel"))
            .await?
            .expect_status(422);
        assert!(!bad.text()?.contains("private-sentinel") && !bad.text()?.contains(&password));
        first
            .post_form("/auth/login/", &submit(&backup.codes()[1]))
            .await?
            .expect_status(303);
    }
    let next = auth.begin_staff_mfa(actor.id).await?;
    let replacement = Totp::from_url(next.provisioning_uri()?).map_err(|_| Error::Internal)?;
    let _fresh = auth
        .confirm_staff_mfa(next, &replacement.generate_current().to_string())
        .await?;
    first
        .post_json(PATH, login(&backup.codes()[2]))
        .await?
        .expect_status(422);
    app.close().await;
    Ok(())
}
