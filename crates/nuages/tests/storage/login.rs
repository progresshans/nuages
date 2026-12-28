//! A site opts into email login after staff, grants, sessions and links
//! have already been issued. The same scenario runs on every query backend.
#[cfg(feature = "sqlite")]
mod preferences;
#[cfg(all(feature = "sqlite", feature = "html"))]
mod profile;
#[cfg(feature = "sqlite")]
mod test_app;

use nuages::prelude::*;
use serde_json::json;
use std::path::Path;

const LOGIN: &str = "/api/auth/login/";
const SIGNUP: &str = "/api/auth/signup/";
const CHANGE: &str = "/api/auth/email/change/";
const CONFIRM: &str = "/api/auth/email/confirm/";
const RESET: &str = "/api/auth/password/reset/";
const CHECK: &str = "https://client.example.test/verify";

pub(super) async fn exercise(definition: impl Fn() -> App, root: &Path) -> Result<()> {
    let password = UuidKey::<()>::new_v4()?.to_string();
    let legacy = definition()
        .accounts(
            Accounts::username()
                .password_profile(PasswordProfile::Argon2id19MiB)
                .local_mailbox()
                .reset_url("/recovery"),
        )
        .api_only()
        .project(root)?;
    let app = legacy.start().await?;
    let auth = app.auth()?;
    let owner = auth.create_user("Doorkeeper", &password).await?;
    auth.set_verified_email(owner.id, "Door@Example.test")
        .await?;
    auth.provision_staff(owner.id, "box_office", "gate.open")
        .await?;
    let session = auth
        .login(&auth.session(None).await?, "Doorkeeper", &password)
        .await?;
    auth.request_reset("Doorkeeper").await?;
    let old = auth.take_mail().unwrap();
    app.close().await;

    let accounts = Accounts::email()
        .password_profile(PasswordProfile::Argon2id7MiB)
        .rehash_from(PasswordProfile::Argon2id19MiB)
        .signup()
        .password_confirmation()
        .local_mailbox()
        .verification_url(CHECK)
        .reset_url("/recovery");
    let current = definition().accounts(accounts).api_only().project(root)?;
    assert!(current.migrations().make()?.is_some());
    current.migration_command("apply").await?;
    assert!(current.migrations().make()?.is_none());
    let app = current.start().await?;
    let auth = app.auth()?;
    assert!(auth.existing_session(session.token()).await?.is_none());
    assert!(
        auth.reset_password(&old.token, &password, &password)
            .await
            .is_err()
    );
    let mut client = app.client();
    let paths = client
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let paths = &paths["paths"];
    for path in [LOGIN, SIGNUP, CHANGE, RESET] {
        let properties = &paths[path]["post"]["requestBody"]["content"]["application/json"]["schema"]
            ["properties"];
        assert_eq!(properties["email"]["format"], "email");
        assert_eq!(properties["username"].is_object(), path == SIGNUP);
    }
    assert!(paths[SIGNUP]["post"]["responses"]["202"].is_object());
    assert!(paths[CONFIRM]["post"]["responses"]["204"].is_object());
    client.get("/auth/email/confirm/").await?.expect_status(404);
    let request = json!({"email":"new@example.test","password":password});
    client
        .post_json(CHANGE, request.clone())
        .await?
        .expect_status(401);
    client
        .post_json(LOGIN, json!({"username":"Doorkeeper","password":password}))
        .await?
        .expect_status(400);
    let credential = json!({"email":"door@EXAMPLE.TEST","password":password});
    let login = client
        .post_json(LOGIN, credential.clone())
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        login["user"],
        json!({"id":owner.id.to_string(),"username":"Doorkeeper"})
    );
    let staff = auth.find_user("Doorkeeper").await?;
    assert!(staff.is_staff() && staff.can("gate.open"));
    let concurrent = auth
        .login(&auth.session(None).await?, "door@example.test", &password)
        .await?;
    client
        .post_json(RESET, json!({"email":"Door@example.test"}))
        .await?
        .expect_status(204);
    let reset = auth.take_mail().unwrap();
    assert!(!reset.is_verification());
    client
        .post_json(
            CHANGE,
            json!({"email":"wrong@example.test","password":"invalid"}),
        )
        .await?
        .expect_status(422);
    assert!(auth.take_mail().is_none());
    client
        .post_json(CHANGE, request.clone())
        .await?
        .expect_status(202);
    let change = auth.take_mail().unwrap();
    assert!(change.is_verification() && change.url().starts_with(CHECK));
    assert!(auth.existing_session(concurrent.token()).await?.is_some());
    // Confirmation can arrive on another device after a process restart.
    app.close().await;
    let app = current.start().await?;
    let mut client = app.client();
    let confirm = json!({"token":change.token,"password":password});
    client
        .post_json(CONFIRM, confirm.clone())
        .await?
        .expect_status(204);
    client.post_json(CONFIRM, confirm).await?.expect_status(422);
    let auth = app.auth()?;
    assert!(auth.existing_session(concurrent.token()).await?.is_none());
    assert!(
        auth.reset_password(&reset.token, &password, &password)
            .await
            .is_err()
    );
    client
        .post_json(LOGIN, credential)
        .await?
        .expect_status(422);
    let user = client
        .post_json(LOGIN, request)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(user["user"], login["user"]);
    let mut guest = app.client();
    let password = UuidKey::<()>::new_v4()?.to_string();
    for (name, address) in [
        ("another", "NEW@example.test"),
        ("DOORKEEPER", "reader@example.test"),
        ("reader", "reader@example.test"),
    ] {
        let data = json!({"username":name,"email":address,"password":password,"password_confirm":password});
        let result = guest
            .post_json(SIGNUP, data)
            .await?
            .expect_status(202)
            .json()?;
        assert_eq!(result, json!({"status":"pending"}));
    }
    let issued = auth.take_mail().unwrap();
    assert!(issued.to == "reader@example.test" && auth.take_mail().is_none());
    let credentials = json!({"email":"Reader@example.test","password":password});
    guest
        .post_json(LOGIN, credentials.clone())
        .await?
        .expect_status(422);
    let confirm = json!({"token":issued.token,"password":password});
    guest
        .raw(
            "POST",
            CONFIRM,
            &[
                ("origin", "http://127.0.0.1:8000"),
                ("content-type", "application/json"),
            ],
            &serde_json::to_vec(&confirm)?,
        )
        .await?
        .expect_status(403);
    guest.post_json(CONFIRM, confirm).await?.expect_status(204);
    let login = guest
        .post_json(LOGIN, credentials)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(login["user"]["username"], "reader");
    let reader = auth.find_user("reader").await?;
    assert!(matches!(
        auth.set_verified_email(reader.id, "new@example.test").await,
        Err(Error::Duplicate)
    ));
    guest
        .post_json(
            CHANGE,
            json!({"email":"next@example.test","password":password}),
        )
        .await?
        .expect_status(202);
    let pending = auth.take_mail().unwrap();
    auth.clear_verified_email(reader.id).await?;
    assert!(auth.confirm_email(&pending.token, &password).await.is_err());
    assert!(guest.get("/api/session/").await?.json()?["user"].is_null());
    app.close().await;
    Ok(())
}

#[cfg(all(feature = "sqlite", feature = "html"))]
#[tokio::test]
async fn html_verification_uses_one_live_hidden_token_and_no_login_fallback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = App::new("Tickets")
        .accounts(Accounts::email().signup().local_mailbox())
        .route(
            Route::page("home", "/", |_: Context| async {
                Response::html(200, "Home".into())
            })
            .public(),
        )
        .project(dir.path())?;
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.client();
    let signup = client
        .get("/auth/signup/?lang=en")
        .await?
        .expect_status(200);
    assert!(signup.text()?.contains("Public username"));
    assert!(signup.text()?.contains("type=\"email\""));
    assert!(!signup.text()?.contains("name=\"password_confirm\""));
    let password = UuidKey::<()>::new_v4()?.to_string();
    let credentials = [
        ("email", "viewer@example.test"),
        ("password", password.as_str()),
    ];
    let response = client
        .post_form(
            "/auth/signup/",
            &[("username", "Viewer"), credentials[0], credentials[1]],
        )
        .await?
        .expect_status(202);
    assert!(!response.text()?.contains(&password));
    let mail = app.auth()?.take_mail().unwrap();
    let link = mail.url();
    let page = link.strip_prefix("http://127.0.0.1:8000").unwrap();
    let response = client.get(page).await?.expect_status(200);
    assert!(response.text()?.matches(&mail.token).count() == 1);
    assert!(!response.text()?.contains("viewer@example.test"));
    client
        .post_form(
            "/auth/email/confirm/",
            &[("token", &mail.token), credentials[1]],
        )
        .await?
        .expect_status(303);
    let expired = client.get(page).await?.expect_status(422);
    assert!(!expired.text()?.contains(&mail.token));
    let login = client.get("/auth/login/").await?.expect_status(200);
    assert!(login.text()?.contains("name=\"email\""));
    assert!(!login.text()?.contains("name=\"username\""));
    client
        .post_form("/auth/login/", &credentials)
        .await?
        .expect_status(303);
    let form = client.get("/auth/email/change/").await?.expect_status(200);
    assert!(!form.text()?.contains("viewer@example.test"));
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn password_activity_is_observable_and_independent_across_app_instances() -> Result<()> {
    let app = App::new("Desk")
        .accounts(
            Accounts::username()
                .password_memory_budget_mib(19)
                .password_queue_capacity(17)
                .password_max_wait(std::time::Duration::from_secs(2)),
        )
        .test()
        .await?;
    let other = App::new("Other")
        .accounts(Accounts::username().password_capacity(2, 0))
        .test()
        .await?;
    let auth = app.auth()?;
    let observer = auth.clone();
    let start = observer.password_snapshot();
    assert_eq!(start.workers, 1);
    assert_eq!(start.max_wait, Some(std::time::Duration::from_secs(2)));
    assert_eq!(start.queue_capacity, Some(17));
    let pw = UuidKey::<()>::new_v4()?.to_string();
    auth.create_user("operator", &pw).await?;
    let mut visitor = app.client();
    visitor
        .post_json(LOGIN, json!({"username":"operator","password":pw}))
        .await?
        .expect_status(200);
    let after = observer.password_snapshot();
    assert_eq!(after.completed - start.completed, 2);
    assert_eq!((after.running, after.queued, after.cancelled), (0, 0, 0));
    assert!(after.compute_us > start.compute_us);
    assert_eq!(auth.password_capacity_rejections(), 0);
    let separate = other.auth()?.password_snapshot();
    assert_eq!(
        (
            separate.workers,
            separate.queue_capacity,
            separate.max_wait,
            separate.completed
        ),
        (2, Some(0), None, 0)
    );
    app.close().await?;
    other.close().await
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn login_failure_limits_apply_to_all_clients_without_spending_successes() -> Result<()> {
    let app = App::new("Desk")
        .accounts(
            Accounts::username()
                .account_action_limit(1, 120)
                .login_failure_limit(1, 300),
        )
        .test()
        .await?;
    let pw = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("reader", &pw).await?;
    let credentials = json!({"username":"reader","password":pw});
    for _ in 0..2 {
        app.client()
            .post_json(LOGIN, credentials.clone())
            .await?
            .expect_status(200);
    }
    app.client()
        .post_json(LOGIN, json!({"username":"READer","password":"wrong"}))
        .await?
        .expect_status(422);
    let denied = app
        .client()
        .post_json(LOGIN, credentials)
        .await?
        .expect_status(429);
    let seconds = denied
        .header("retry-after")
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!((1..=300).contains(&seconds));
    app.close().await
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn password_wait_inherits_the_original_http_budget_and_releases_the_request() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    // Consume the first request's budget before the handler reaches the
    // password executor. Even a much longer local timeout must not reset it.
    let first = AtomicBool::new(true);
    let delay_login_once = Middleware::new(move |request| {
        let delay = request.route_pattern() == Some(LOGIN) && first.swap(false, Ordering::Relaxed);
        async move {
            if delay {
                tokio::time::sleep(Duration::from_millis(350)).await;
            }
            Ok(())
        }
    });
    let app = App::new("Desk")
        .request_capacity(1, 0)
        .request_wait_timeout(Duration::from_millis(300))
        .accounts(
            Accounts::username()
                .login_failure_limit(1, 60)
                .password_max_wait(Duration::from_secs(60)),
        )
        .middleware(delay_login_once)
        .test()
        .await?;
    let auth = app.auth()?;
    let pw = UuidKey::<()>::new_v4()?.to_string();
    auth.create_user("reader", &pw).await?;
    let credentials = json!({"username":"reader","password":pw});
    let mut client = app.client();
    let csrf = client.csrf().await?;
    let before = auth.password_snapshot();
    assert!(before.queue_capacity.is_none());
    let response = client
        .post_json(LOGIN, credentials.clone())
        .await?
        .expect_status(503);
    assert_eq!(response.json()?["code"], "unavailable");
    let after = auth.password_snapshot();
    assert_eq!(after.completed, before.completed);
    assert_eq!(after.timed_out, before.timed_out + 1);
    assert_eq!((after.running, after.queued), (0, 0));
    let requests = app.metrics().request_snapshot();
    assert_eq!(
        (
            requests.active,
            requests.waiting,
            requests.rejected,
            requests.timed_out
        ),
        (0, 0, 0, 0)
    );
    let guest = client
        .get("/api/session/")
        .await?
        .expect_status(200)
        .json()?;
    assert!(guest["user"].is_null());
    assert_eq!(guest["csrf"], csrf);
    let signed = client
        .post_json(LOGIN, credentials)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(signed["user"]["username"], "reader");
    assert_ne!(signed["csrf"], csrf);
    app.close().await
}
