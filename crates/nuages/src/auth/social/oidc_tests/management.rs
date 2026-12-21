//! The original signed-in browser and a returning one manage a passwordless
//! account. Every request uses the ordinary session and CSRF middleware.
#![cfg(feature = "google")]

use super::*;

const METHODS: &str = "/api/auth/methods/";
const SET: &str = "/api/auth/password/set/";
const ISSUE: &str = "/api/auth/recovery-key/";
const RECOVER: &str = "/api/auth/recover/";
const ADDRESS: &str = "manager@example.test";

fn identity() -> Reply {
    Reply::Claims(json!({"sub":"manager","email":ADDRESS,"hd":"example.test"}))
}

async fn methods(c: &mut Client) -> Result<Value> {
    let value = c.get(METHODS).await?.expect_status(200).json()?;
    assert!(value.get("recovery_key").is_none());
    Ok(value)
}

fn google(methods: &Value) -> &Value {
    methods["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["slug"] == "google")
        .unwrap()
}

async fn action(server: &Mock, c: &mut Client, action: &str) -> Result<Value> {
    let path = server.begin(c, action, identity()).await?;
    callback(c, &path, &server.api("pending")).await?;
    let step = enrollment::pending(server, c).await?;
    assert_eq!(step["action"], action);
    Ok(json!({"action":action, "ticket":step["ticket"]}))
}

async fn protected(c: &mut Client, path: &str, data: Value) -> Result<()> {
    let status = c.post_json(path, data).await?.status();
    assert!(
        matches!(status, 403 | 422),
        "unexpected {path} response {status}"
    );
    Ok(())
}

async fn password_login(app: &Application, password: &str) -> Result<Client> {
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"email":ADDRESS,"password":password}),
    )
    .await?
    .expect_status(200);
    Ok(c)
}

#[tokio::test]
async fn passwordless_management_and_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let server = Mock::new(GOOGLE).await?;
    let accounts = Accounts::email()
        .social_signup()
        .local_mailbox()
        .verification_url("/verify/")
        .reset_url("/recover/");
    let app = start(dir.path(), server.enable(accounts), None, false).await?;
    exercise(&app, &server).await?;
    app.close().await;
    Ok(())
}

pub(super) async fn exercise(app: &Application, server: &Mock) -> Result<()> {
    let confirm = server.api("confirm");
    let unlink = server.api("unlink");
    let mut first = app.client();
    first.get(METHODS).await?.expect_status(401);
    let pending = enrollment::begin(server, &mut first, identity()).await?;
    let created = first
        .post_json(&confirm, enrollment::signup(&pending, "Manager"))
        .await?
        .expect_status(201)
        .json()?;
    let initial = created["recovery_key"].as_str().unwrap();
    assert!(!initial.is_empty());
    let state = methods(&mut first).await?;
    assert_eq!(state["verified_email"], ADDRESS);
    assert_eq!(state["has_password"], false);
    assert_eq!(state["has_recovery_key"], true);
    assert_eq!(state["recent"], true);
    assert_eq!(google(&state)["linked"], true);
    assert_eq!(google(&state)["can_unlink"], false);
    first
        .post_json(&unlink, json!({}))
        .await?
        .expect_status(409);
    first
        .raw(
            "POST",
            ISSUE,
            &[("origin", ORIGIN), ("content-type", "application/json")],
            b"{}",
        )
        .await?
        .expect_status(403);
    let rotated = first
        .post_json(ISSUE, json!({}))
        .await?
        .expect_status(200)
        .json()?;
    assert!(rotated["recovery_key"].is_string() && rotated["recovery_key"] != initial);
    assert_eq!(methods(&mut first).await?["recent"], false);
    protected(&mut first, ISSUE, json!({})).await?;

    let password = token()?;
    let set = json!({"password":password,"password_confirm":password});
    let mut restore = app.client();
    let mut recovery = set.clone();
    recovery["recovery_key"] = initial.into();
    restore
        .post_json(RECOVER, recovery.clone())
        .await?
        .expect_status(422);

    let mut second = app.client();
    let login = action(server, &mut second, "login").await?;
    second.post_json(&confirm, login).await?.expect_status(200);
    assert_eq!(methods(&mut second).await?["recent"], false);
    protected(&mut second, SET, set.clone()).await?;
    let reauth = action(server, &mut second, "reauth").await?;
    first
        .post_json(&confirm, reauth.clone())
        .await?
        .expect_status(422);
    second
        .post_json(&confirm, reauth.clone())
        .await?
        .expect_status(204);
    second.post_json(&confirm, reauth).await?.expect_status(422);
    assert_eq!(methods(&mut second).await?["recent"], true);
    second.post_json(SET, set).await?.expect_status(204);
    for c in [&mut first, &mut second] {
        assert!(c.get(SESSION).await?.json()?["user"].is_null());
    }

    // Installing the first password invalidated the last passwordless key.
    recovery["recovery_key"] = rotated["recovery_key"].clone();
    restore
        .post_json(RECOVER, recovery)
        .await?
        .expect_status(422);
    let mut local = password_login(app, &password).await?;
    let state = methods(&mut local).await?;
    assert_eq!(state["has_password"], true);
    assert_eq!(state["has_recovery_key"], false);
    assert_eq!(google(&state)["can_unlink"], true);
    protected(&mut local, ISSUE, json!({})).await?;
    protected(&mut local, &unlink, json!({})).await?;
    let fresh = local
        .post_json(ISSUE, json!({"password":password}))
        .await?
        .expect_status(200)
        .json()?;
    let replacement = token()?;
    let recovery = json!({
        "recovery_key":fresh["recovery_key"], "password":replacement, "password_confirm":replacement
    });
    restore
        .post_json(RECOVER, recovery.clone())
        .await?
        .expect_status(204);
    assert!(restore.get(SESSION).await?.json()?["user"].is_null());
    assert!(local.get(SESSION).await?.json()?["user"].is_null());
    restore
        .post_json(RECOVER, recovery)
        .await?
        .expect_status(422);
    let mut user = password_login(app, &replacement).await?;
    assert_eq!(methods(&mut user).await?["has_recovery_key"], false);
    protected(&mut user, &unlink, json!({"password":password})).await?;
    user.post_json(&unlink, json!({"password":replacement}))
        .await?
        .expect_status(204);
    let mut user = password_login(app, &replacement).await?;
    assert_eq!(google(&methods(&mut user).await?)["linked"], false);
    let mut link = action(server, &mut user, "link").await?;
    protected(&mut user, &confirm, link.clone()).await?;
    link["password"] = replacement.into();
    user.post_json(&confirm, link).await?.expect_status(204);
    Ok(())
}
