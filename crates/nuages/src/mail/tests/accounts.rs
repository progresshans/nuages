use super::*;
use crate::{App, Application, UuidKey, auth::Accounts};
use serde_json::json;
use tokio::sync::{Notify, mpsc};

const VERIFY: &str = "https://accounts.example.test/verify?token=";
const RESET: &str = "https://accounts.example.test/recover?token=";

pub(in crate::mail) async fn site(
    mailer: Mailer,
    capacity: u16,
) -> Result<(tempfile::TempDir, Application)> {
    let root = tempfile::tempdir()?;
    let project = App::new("Accounts")
        .origin("https://accounts.example.test")
        .accounts(
            Accounts::email()
                .signup()
                .mailer(mailer)
                .mail_capacity(capacity)
                .verification_url("/verify")
                .reset_url("/recover"),
        )
        .api_only()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    Ok((root, project.start().await?))
}

fn link(mail: &Mail, prefix: &str) -> String {
    let mut tokens = mail
        .text()
        .lines()
        .filter_map(|line| line.strip_prefix(prefix));
    let token = tokens.next().expect("absolute application link");
    assert!(tokens.next().is_none());
    assert!(token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()));
    token.to_owned()
}

#[test]
fn remote_links_require_trusted_https_and_enabled_client_pages() -> Result<()> {
    let root = tempfile::tempdir()?;
    let accounts = Accounts::email()
        .signup()
        .mailer(Mailer::provider(|_| async { Ok(()) }));
    assert!(
        App::new("Accounts")
            .api_only()
            .accounts(accounts.clone())
            .project(root.path())
            .is_err()
    );
    let accounts = accounts.verification_url("/verify");
    assert!(
        App::new("Accounts")
            .api_only()
            .accounts(accounts.clone())
            .project(root.path())
            .is_err()
    );
    let accounts = accounts.verification_url("https://example.test/verify");
    App::new("Accounts")
        .api_only()
        .accounts(accounts.clone())
        .project(root.path())?;
    assert!(accounts.clone().mail_capacity(0).validate().is_err());
    assert!(
        accounts
            .reset_url("http://localhost/reset")
            .validate()
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn typed_messages_follow_signup_change_and_reset_commit_boundaries() -> Result<()> {
    let inbox = Mailer::local();
    let (_dir, app) = site(inbox.clone(), 1).await?;
    let auth = app.auth()?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/signup/",
            json!({
                "username": "Reader", "email": ADDRESS, "password": password
            }),
        )
        .await?
        .expect_status(202);
    assert!(auth.take_mail().is_none());
    let mail = inbox.take().unwrap();
    assert_eq!(mail.to(), ADDRESS.to_ascii_lowercase());
    assert!(!mail.text().contains(&password));
    auth.confirm_email(&link(&mail, VERIFY), &password).await?;
    let session = auth
        .login(&auth.session(None).await?, ADDRESS, &password)
        .await?;
    let next = "changed@example.test";
    let db = app.state.pool.sqlite();
    sqlx::query(
        "CREATE TRIGGER fail_audit BEFORE INSERT ON nuages_account_audit
        WHEN NEW.action='login.address_requested' BEGIN SELECT RAISE(ABORT,'audit'); END",
    )
    .execute(db)
    .await?;
    assert!(
        auth.request_email_change(&session, next, &password)
            .await
            .is_err()
    );
    assert!(inbox.take().is_none());
    sqlx::query("DROP TRIGGER fail_audit").execute(db).await?;
    auth.request_email_change(&session, next, &password).await?;
    let mail = inbox.take().unwrap();
    assert_eq!(mail.to(), next);
    auth.confirm_email(&link(&mail, VERIFY), &password).await?;
    auth.request_reset(ADDRESS).await?;
    assert!(inbox.take().is_none());
    auth.request_reset(next).await?;
    let mail = inbox.take().unwrap();
    assert_eq!(mail.to(), next);
    let token = link(&mail, RESET);
    let new = UuidKey::<()>::new_v4()?.to_string();
    auth.reset_password(&token, &new, &new).await?;
    assert!(auth.reset_password(&token, &new, &new).await.is_err());
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn late_provider_failure_cannot_reissue_links_or_disclose_account_status() -> Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let gate = Arc::new(Notify::new());
    let signal = gate.clone();
    let provider = Mailer::provider(move |mail| {
        let wait = signal.clone();
        let _ = tx.send(mail);
        async move {
            wait.notified().await;
            Err(DeliveryError::Unknown)
        }
    });
    let (_dir, app) = site(provider, 3).await?;
    let auth = app.auth()?;
    let owner = auth
        .create_user("Reader", &UuidKey::<()>::new_v4()?.to_string())
        .await?;
    auth.set_verified_email(owner.id, ADDRESS).await?;
    let mut client = app.client();
    let reset = "/api/auth/password/reset/";
    client
        .post_json(reset, json!({"email":ADDRESS}))
        .await?
        .expect_status(204);
    let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .map_err(|_| Error::Timeout)?
        .unwrap();
    client
        .post_json(reset, json!({"email":"unknown@example.test"}))
        .await?
        .expect_status(204);
    client
        .post_json(reset, json!({"email":ADDRESS}))
        .await?
        .expect_status(204);
    let second = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .map_err(|_| Error::Timeout)?
        .unwrap();
    // All three slots, including the address miss, are now reserved. No lookup, no new proof, same 503.
    for email in [ADDRESS, "unknown@example.test"] {
        client
            .post_json("/api/auth/password/reset/", json!({"email":email}))
            .await?
            .expect_status(503);
    }
    let old = link(&first, RESET);
    let latest = link(&second, RESET);
    let next = UuidKey::<()>::new_v4()?.to_string();
    assert!(auth.reset_password(&old, &next, &next).await.is_err());
    auth.reset_password(&latest, &next, &next).await?;
    gate.notify_waiters();
    app.close().await;
    assert!(rx.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn missing_and_verified_recipients_share_the_same_admission_window() -> Result<()> {
    for existing in [false, true] {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let provider = Mailer::provider(move |_| {
            let _ = tx.send(());
            async { Ok(()) }
        });
        let (_dir, app) = site(provider, 1).await?;
        let auth = app.auth()?;
        if existing {
            let user = auth
                .create_user("reader", &UuidKey::<()>::new_v4()?.to_string())
                .await?;
            auth.set_verified_email(user.id, ADDRESS).await?;
        }
        let mut browser = app.client();
        let path = "/api/auth/password/reset/";
        browser
            .post_json(path, json!({"email":ADDRESS}))
            .await?
            .expect_status(204);
        if existing {
            assert!(
                tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .unwrap()
                    .is_some()
            );
        }
        browser
            .post_json(path, json!({"email":"unregistered@example.test"}))
            .await?
            .expect_status(503);
        tokio::time::timeout(Duration::from_secs(5), app.close())
            .await
            .map_err(|_| Error::Timeout)?;
        assert!(rx.try_recv().is_err());
    }
    Ok(())
}
