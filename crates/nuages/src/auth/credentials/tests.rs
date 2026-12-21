use super::{Auth, Error, NO_PASSWORD, Result};
use crate::{
    App, Application,
    auth::{Accounts, Actor, token},
};
use serde_json::json;
use tempfile::TempDir;

async fn site(accounts: Accounts) -> Result<(TempDir, Application)> {
    let root = tempfile::tempdir()?;
    let project = App::new("Accounts")
        .accounts(accounts.local_mailbox().reset_url("/reset"))
        .api_only()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    Ok((root, project.start().await?))
}

async fn passwordless(auth: &Auth, name: &str) -> Result<Actor> {
    let mut tx = auth.pool.begin_write().await?;
    let actor = auth
        .insert_user(&mut tx, name.into(), NO_PASSWORD.into(), "signup")
        .await?;
    tx.commit().await?;
    Ok(actor)
}

#[tokio::test]
async fn disabled_and_unknown_credentials_match_but_damaged_storage_remains_an_error() -> Result<()>
{
    let (_root, app) = site(Accounts::username()).await?;
    let auth = app.auth()?;
    let actor = passwordless(auth, "Guest").await?;
    let mut browser = app.client();
    let mut failures = vec![];
    for (username, password) in [
        ("Guest", NO_PASSWORD),
        ("Guest", "anything"),
        ("Unknown", NO_PASSWORD),
    ] {
        let denied = browser
            .post_json(
                "/api/auth/login/",
                json!({"username":username,"password":password}),
            )
            .await?
            .expect_status(422)
            .json()?;
        failures.push(denied["errors"].clone());
    }
    assert!(failures.windows(2).all(|pair| pair[0] == pair[1]));
    assert_eq!(failures[0][0]["code"], "invalid_credentials");
    assert!(browser.get("/api/session/").await?.json()?["user"].is_null());
    assert!(matches!(
        auth.verify_current_password(actor.id, NO_PASSWORD).await,
        Err(Error::Validation(_))
    ));

    // A display name equal to a verified address does not own that mailbox.
    let copy = passwordless(auth, "owner@example.test").await?;
    auth.set_verified_email(actor.id, "Owner@Example.Test")
        .await?;
    auth.set_active(actor.id, false).await?;
    {
        let mut conn = auth.pool.acquire().await?;
        assert_eq!(
            auth.email_owner_on(&mut conn, "owner@example.test").await?,
            Some(actor.id)
        );
        assert_eq!(
            auth.verified_address_on(&mut conn, actor.id)
                .await?
                .as_deref(),
            Some("Owner@Example.Test")
        );
        assert!(
            auth.verified_address_on(&mut conn, copy.id)
                .await?
                .is_none()
        );
        assert!(!auth.local_login_on(&mut conn, actor.id).await?);
    }
    for name in ["Guest", "owner@example.test", "Unknown"] {
        auth.request_reset(name).await?;
        assert!(auth.take_mail().is_none());
    }
    sqlx::query("UPDATE nuages_user SET password_hash = ? WHERE id = ?")
        .bind(format!("{NO_PASSWORD}x"))
        .bind(copy.id)
        .execute(auth.pool.sqlite())
        .await?;
    let guest = auth.session(None).await?;
    assert!(matches!(
        auth.login(&guest, "owner@example.test", NO_PASSWORD).await,
        Err(Error::Storage)
    ));
    let mut conn = auth.pool.acquire().await?;
    assert!(matches!(
        auth.has_password_on(&mut conn, copy.id).await,
        Err(Error::Storage)
    ));
    Ok(())
}

#[tokio::test]
async fn verified_mailbox_installs_once_and_revokes_prior_sessions_without_signing_in() -> Result<()>
{
    let (_root, app) = site(Accounts::email()).await?;
    let auth = app.auth()?;
    let actor = passwordless(auth, "Visitor").await?;
    auth.set_verified_email(actor.id, "former@example.test")
        .await?;
    auth.request_reset("former@example.test").await?;
    let expired = auth.take_mail().unwrap();
    auth.set_verified_email(actor.id, "new@example.test")
        .await?;
    assert!(auth.check_reset_token(&expired.token).await.is_err());
    let anonymous = auth.session(None).await?;
    let signed_in = {
        // Use the same credential rotation as a confirmed external login.
        let mut tx = auth.pool.begin_write().await?;
        auth.lock_active(&mut tx, actor.id)
            .await?
            .ok_or(Error::LoginRequired)?;
        let owner = auth.actor_by_id(&mut tx, actor.id).await?;
        let session = auth.rotate_session(&mut tx, &anonymous, owner).await?;
        tx.commit().await?;
        session
    };
    let mut browser = app.client();
    let path = "/api/auth/password/reset/";
    let miss = browser
        .post_json(path, json!({"email":"missing@example.test"}))
        .await?;
    let request = browser
        .post_json(path, json!({"email":"NEw@Example.Test"}))
        .await?;
    assert!((200..300).contains(&request.status()));
    assert_eq!(miss.status(), request.status());
    assert_eq!(miss.bytes(), request.bytes());
    let mail = auth.take_mail().unwrap();
    assert_eq!(mail.to, "new@example.test");
    assert!(auth.take_mail().is_none());
    let password = token()?;
    let db = auth.pool.sqlite();
    sqlx::query(
        "CREATE TRIGGER reject_install BEFORE INSERT ON nuages_account_audit
         WHEN NEW.action = 'password.installed' BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END"
    ).execute(db).await?;
    assert!(
        auth.reset_password(&mail.token, &password, &password)
            .await
            .is_err()
    );
    auth.check_reset_token(&mail.token).await?;
    assert!(auth.existing_session(signed_in.token()).await?.is_some());
    sqlx::query("DROP TRIGGER reject_install")
        .execute(db)
        .await?;
    let confirm = json!({"token":mail.token, "password":password, "password_confirm":password});
    let path = "/api/auth/password/confirm/";
    browser
        .post_json(path, confirm.clone())
        .await?
        .expect_status(204);
    browser.post_json(path, confirm).await?.expect_status(422);
    assert!(browser.get("/api/session/").await?.json()?["user"].is_null());
    assert!(auth.existing_session(signed_in.token()).await?.is_none());
    let next = auth.session(None).await?;
    let new = auth.login(&next, "new@example.test", &password).await?;
    assert_eq!(new.actor().unwrap().id, actor.id);
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM nuages_account_audit WHERE action = 'password.installed'",
    )
    .fetch_one(db)
    .await?;
    assert_eq!(events, 1);
    Ok(())
}

#[tokio::test]
async fn direct_install_cannot_replace_an_existing_password_or_leave_a_pending_reset() -> Result<()>
{
    let (_root, app) = site(Accounts::username()).await?;
    let auth = app.auth()?;
    let actor = passwordless(auth, "Guest").await?;
    auth.set_verified_email(actor.id, "guest@example.test")
        .await?;
    auth.request_reset("Guest").await?;
    let old_link = auth.take_mail().unwrap();
    let password = token()?;
    let hash = auth.passwords.hash(&password).await?;
    let mut tx = auth.pool.begin_write().await?;
    assert!(!auth.has_password_on(&mut tx, actor.id).await?);
    assert!(!auth.local_login_on(&mut tx, actor.id).await?);
    let event = auth.install_password_on(&mut tx, actor.id, &hash).await?;
    tx.commit().await?;
    event.committed();
    assert!(auth.check_reset_token(&old_link.token).await.is_err());
    let mut tx = auth.pool.begin_write().await?;
    assert!(auth.local_login_on(&mut tx, actor.id).await?);
    assert!(matches!(
        auth.install_password_on(&mut tx, actor.id, &hash).await,
        Err(Error::Conflict("password_already_set"))
    ));
    tx.rollback().await?;
    auth.login(&auth.session(None).await?, "Guest", &password)
        .await?;
    Ok(())
}

#[cfg(feature = "mfa")]
#[tokio::test]
async fn a_staff_promotion_requires_a_working_local_identifier_and_password() -> Result<()> {
    let (_root, app) =
        site(Accounts::email().staff_mfa("Desk", crate::auth::random_bytes()?, 900)).await?;
    let auth = app.auth()?;
    let password = token()?;
    let staff = passwordless(auth, "Editor").await?;
    auth.set_verified_email(staff.id, "editor@example.test")
        .await?;
    let other = auth.create_user("Other", &password).await?;
    auth.set_membership(other.id, "desk", true).await?;
    assert!(matches!(
        auth.set_staff(other.id, true).await,
        Err(Error::Conflict("local_login_required"))
    ));
    assert!(matches!(
        auth.provision_staff(staff.id, "desk", "desk.edit").await,
        Err(Error::Conflict("local_login_required"))
    ));
    assert!(!auth.find_user("Editor").await?.is_staff());
    assert!(!auth.find_user("Other").await?.can("desk.edit"));
    auth.request_reset("editor@example.test").await?;
    let setup = auth.take_mail().unwrap();
    auth.reset_password(&setup.token, &password, &password)
        .await?;
    auth.provision_staff(staff.id, "desk", "desk.edit").await?;
    assert!(auth.find_user("Editor").await?.is_staff());
    let guest = auth.session(None).await?;
    assert!(matches!(
        auth.login(&guest, "editor@example.test", &password).await,
        Err(Error::Validation(_))
    ));
    Ok(())
}
