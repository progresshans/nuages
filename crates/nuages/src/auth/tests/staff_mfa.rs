use super::*;
use crate::App;
use totp_rs::Totp;

#[tokio::test]
async fn enrollment_and_recovery_only_take_effect_after_the_audit_commits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = App::new("Desk")
        .accounts(Accounts::username().staff_mfa("Desk", random_bytes()?, 600))
        .project(root.path())?;
    site.migrations().make()?;
    site.migration_command("apply").await?;
    let app = site.start().await?;
    let auth = app.auth()?;
    let pw = token()?;
    let id = auth.create_user("staff", &pw).await?.id;
    auth.set_staff(id, true).await?;
    let stale = auth.begin_staff_mfa(id).await?;
    let device = Totp::from_url(stale.provisioning_uri()?).map_err(|_| Error::Internal)?;
    auth.set_membership(id, "desk", true).await?;
    assert!(matches!(
        auth.confirm_staff_mfa(stale, &device.generate_current().to_string())
            .await,
        Err(Error::Forbidden)
    ));
    let pending = auth.begin_staff_mfa(id).await?;
    let device = Totp::from_url(pending.provisioning_uri()?).map_err(|_| Error::Internal)?;
    let recovery = auth
        .confirm_staff_mfa(pending, &device.generate_current().to_string())
        .await?;
    let db = auth.pool.sqlite();
    let ciphertext: Vec<u8> = sqlx::query_scalar("SELECT sealed FROM nuages_staff_device")
        .fetch_one(db)
        .await?;
    let secret = device.secret().as_bytes();
    assert!(!ciphertext.windows(secret.len()).any(|v| v == secret));
    let session = auth.session(None).await?;
    let code = &recovery.codes()[0];
    sqlx::query("CREATE TRIGGER reject_change BEFORE INSERT ON nuages_account_audit BEGIN SELECT RAISE(ABORT, 'intended'); END").execute(db).await?;
    assert!(
        auth.login_with_factor(&session, "staff", &pw, code)
            .await
            .is_err()
    );
    let original: Vec<u8> = sqlx::query_scalar("SELECT sealed FROM nuages_staff_device")
        .fetch_one(db)
        .await?;
    assert!(original == ciphertext);
    sqlx::query("DROP TRIGGER reject_change")
        .execute(db)
        .await?;
    let logged_in = auth.login_with_factor(&session, "staff", &pw, code).await?;
    assert!(auth.existing_session(session.token()).await?.is_none());
    let left: i64 =
        sqlx::query_scalar("SELECT expires_at - unixepoch() FROM nuages_session WHERE user_id=?")
            .bind(id)
            .fetch_one(db)
            .await?;
    assert!((1..=600).contains(&left));
    auth.set_permission("desk", "approve", true).await?;
    assert!(auth.existing_session(logged_in.token()).await?.is_none());
    app.close().await;
    Ok(())
}
