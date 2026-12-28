//! Browser security at the real router boundary, including multiple devices.
use nuages::{Client, Error, Result, auth::Accounts};
use serde_json::{Value, json};

const ORIGIN: &str = "https://board.example.test";
const FRONTEND: &str = "https://frontend.example.test/set-password/";
const SESSION: &str = "/api/session/";
const LOGIN: &str = "/api/auth/login/";
const LOGOUT: &str = "/api/auth/logout/";
const SIGNUP: &str = "/api/auth/signup/";
const RESET: &str = "/api/auth/password/reset/";
const CONFIRM: &str = "/api/auth/password/confirm/";

async fn session(browser: &mut Client) -> Result<Value> {
    browser.get(SESSION).await?.expect_status(200).json()
}

#[tokio::test]
async fn browser_identity_rotates_and_recovery_revokes_every_device() -> Result<()> {
    let root = tempfile::Builder::new().rand_bytes(24).tempdir()?;
    let project = board_app::app()
        .origin(ORIGIN)
        .accounts(Accounts::default().local_mailbox().reset_url(FRONTEND))
        .api_only()
        .project(root.path())?;
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    assert!(app.auth()?.config().recovery_enabled());
    let mut phone = app.client();
    let mut laptop = app.client();
    let mut replay = app.client();
    let password = root.path().file_name().unwrap().to_str().unwrap();
    let credentials = json!({"username":"writer", "password":password});
    let mut signup = credentials.clone();
    signup["password_confirm"] = password.into();
    let anon = phone.get(SESSION).await?.expect_status(200);
    let initial_cookie = anon.header("set-cookie").expect("session cookie");
    assert!(initial_cookie.starts_with("__Host-") && initial_cookie.contains("Secure"));
    assert!(initial_cookie.contains("HttpOnly") && initial_cookie.contains("SameSite=Lax"));
    let anonymous = anon.json()?;
    assert!(anonymous["user"].is_null());
    let pre_login = anonymous["csrf"].as_str().expect("browser token");

    for headers in [
        vec![("origin", ORIGIN), ("content-type", "application/json")],
        vec![
            ("origin", "https://different.example.test"),
            ("content-type", "application/json"),
            ("x-csrf-token", pre_login),
        ],
    ] {
        let response = phone
            .raw("POST", SIGNUP, &headers, &serde_json::to_vec(&signup)?)
            .await?
            .expect_status(403);
        assert_eq!(response.json()?["code"], "csrf_failed");
        assert!(!response.text()?.contains(password));
    }
    let mut elevated = signup.clone();
    elevated["staff"] = true.into();
    elevated["permissions"] = json!(["board.publish"]);
    phone.post_json(SIGNUP, elevated).await?.expect_status(403);
    assert!(matches!(
        app.auth()?.find_user("writer").await,
        Err(Error::NotFound)
    ));
    let registered = phone
        .post_json(SIGNUP, signup)
        .await?
        .expect_status(201)
        .json()?;
    let user = app.auth()?.find_user("writer").await?;
    assert_eq!(
        registered,
        json!({"id":user.id.to_string(), "username":"writer"})
    );
    assert!(session(&mut phone).await?["user"].is_null());

    for name in ["missing", "writer"] {
        let result = phone
            .post_json(RESET, json!({"username":name}))
            .await?
            .expect_status(204);
        assert!(result.bytes().is_empty());
    }
    assert!(app.auth()?.take_mail().is_none());
    app.auth()?
        .set_verified_email(user.id, "writer@example.test")
        .await?;
    phone
        .post_json(
            RESET,
            json!({"username":"writer", "email":"outsider@example.test"}),
        )
        .await?
        .expect_status(400);
    assert!(app.auth()?.take_mail().is_none());

    let signed = phone
        .post_json(LOGIN, credentials.clone())
        .await?
        .expect_status(200);
    let cookie = signed.header("set-cookie").expect("rotated cookie");
    let current = signed.json()?;
    assert_eq!(current["user"], registered);
    let csrf = current["csrf"].as_str().expect("new token");
    assert!(cookie != initial_cookie && csrf != pre_login);
    assert!(!signed.text()?.contains(password) && !signed.text()?.contains("writer@example.test"));
    let old_cookie = initial_cookie.split(';').next().unwrap();
    let stale = replay
        .raw("GET", SESSION, &[("cookie", old_cookie)], &[])
        .await?
        .expect_status(200);
    assert!(stale.json()?["user"].is_null());
    laptop
        .post_json(LOGIN, credentials.clone())
        .await?
        .expect_status(200);
    phone
        .raw(
            "POST",
            LOGOUT,
            &[("origin", ORIGIN), ("x-csrf-token", pre_login)],
            &[],
        )
        .await?
        .expect_status(403);
    assert_eq!(session(&mut phone).await?["user"], registered);
    let logout = phone
        .raw(
            "POST",
            LOGOUT,
            &[("origin", ORIGIN), ("x-csrf-token", csrf)],
            &[],
        )
        .await?
        .expect_status(204);
    assert!(logout.bytes().is_empty());
    assert!(
        logout
            .header("set-cookie")
            .is_some_and(|s| s.contains("Max-Age=0"))
    );
    let from_cache = replay
        .raw(
            "GET",
            SESSION,
            &[("cookie", cookie.split(';').next().unwrap())],
            &[],
        )
        .await?
        .expect_status(200);
    assert!(from_cache.json()?["user"].is_null());
    assert_eq!(session(&mut laptop).await?["user"], registered);
    phone
        .post_json(LOGIN, credentials.clone())
        .await?
        .expect_status(200);

    let request = phone
        .post_json(RESET, json!({"username":"writer"}))
        .await?
        .expect_status(204);
    assert!(request.bytes().is_empty());
    let mail = app.auth()?.take_mail().expect("one private message");
    assert_eq!(mail.to, "writer@example.test");
    // Exercise the token from the delivered frontend URL. Do not reconstruct
    // the link using the expected base URL in the test.
    let link = mail.url();
    let prefix = format!("{FRONTEND}?token=");
    let reset_token = link.strip_prefix(&prefix).expect("frontend link");
    assert!(reset_token == mail.token);
    let replacement = format!("{password}-changed");
    let reset =
        json!({"token":reset_token, "password":replacement, "password_confirm":replacement});
    let mut mismatch = reset.clone();
    mismatch["password_confirm"] = "different".into();
    let invalid = phone.post_json(CONFIRM, mismatch).await?.expect_status(422);
    assert_eq!(invalid.json()?["errors"][0]["code"], "password_mismatch");
    assert!(!invalid.text()?.contains(&mail.token) && !invalid.text()?.contains(password));
    assert_eq!(session(&mut laptop).await?["user"], registered);
    let done = phone
        .post_json(CONFIRM, reset.clone())
        .await?
        .expect_status(204);
    assert!(
        done.header("set-cookie")
            .is_some_and(|s| s.contains("Max-Age=0"))
    );
    assert!(session(&mut phone).await?["user"].is_null());
    assert!(session(&mut laptop).await?["user"].is_null());
    let used = phone.post_json(CONFIRM, reset).await?.expect_status(422);
    assert_eq!(used.json()?["errors"][0]["code"], "invalid_reset_token");
    assert!(!used.text()?.contains(&mail.token));
    phone
        .post_json(LOGIN, credentials)
        .await?
        .expect_status(422);
    phone
        .post_json(LOGIN, json!({"username":"writer","password":replacement}))
        .await?
        .expect_status(200);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn disabled_signup_has_no_route_and_throttling_returns_retry_after() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = board_app::app()
        .accounts(
            Accounts::username()
                .local_mailbox()
                .reset_url("/frontend/confirm/")
                .account_action_limit(1, 120)
                .login_failure_limit(2, 120),
        )
        .api_only()
        .project(root.path())?;
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut browser = app.client();
    assert!(project.describe()["paths"].get(SIGNUP).is_none());
    browser
        .post_json(SIGNUP, json!({}))
        .await?
        .expect_status(404);
    let attempt = json!({"username":"absent", "password":"invalid"});
    browser
        .post_json(LOGIN, attempt.clone())
        .await?
        .expect_status(422);
    browser
        .post_json(RESET, json!({"username":"ABSENT"}))
        .await?
        .expect_status(204);
    // The reset budget is spent, but the second password failure is still allowed.
    browser
        .post_json(LOGIN, attempt.clone())
        .await?
        .expect_status(422);
    for (path, body) in [(LOGIN, attempt), (RESET, json!({"username":"absent"}))] {
        let limited = browser.post_json(path, body).await?.expect_status(429);
        assert_eq!(limited.json()?["code"], "rate_limited");
        let retry = limited
            .header("retry-after")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap();
        assert!((1..=120).contains(&retry));
    }
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn headless_board_without_a_frontend_omits_recovery_entirely() -> Result<()> {
    let root = tempfile::tempdir()?;
    let board = board_app::app();
    #[cfg(feature = "html")]
    let board = board.api_only();
    let project = board.project(root.path())?;
    let spec = project.describe();
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let auth = app.auth()?;
    assert!(!auth.config().recovery_enabled());
    let mut browser = app.client();
    for path in [RESET, CONFIRM] {
        assert!(spec["paths"].get(path).is_none());
        browser.post_json(path, json!({})).await?.expect_status(404);
    }
    browser
        .get("/auth/password/confirm/")
        .await?
        .expect_status(404);
    assert!(matches!(
        auth.request_reset("writer").await,
        Err(Error::Forbidden)
    ));
    assert!(auth.take_mail().is_none());
    app.close().await;
    Ok(())
}

#[test]
fn invalid_account_settings_stop_project_assembly_before_storage() -> Result<()> {
    let root = tempfile::tempdir()?;
    for config in [
        Accounts::default().session_lifetime(120, 60),
        Accounts::default()
            .mailbox_dir(root.path().join("mail"))
            .reset_url("http://example.test/reset/"),
    ] {
        assert!(
            board_app::app()
                .accounts(config)
                .project(root.path())
                .is_err()
        );
    }
    assert!(std::fs::read_dir(root.path())?.next().is_none());
    Ok(())
}
