use super::*;

#[test]
fn delivery_and_address_rules_are_explicit() {
    assert!(Accounts::email().signup().validate().is_err());
    let local = Accounts::email().signup().local_mailbox();
    assert!(
        local
            .clone()
            .for_web(false, "http://127.0.0.1:8000")
            .validate()
            .is_err()
    );
    assert!(
        local
            .clone()
            .verification_url("//external.test")
            .validate()
            .is_err()
    );
    let headless = local
        .verification_url("https://app.example.test/verify")
        .for_web(false, "http://127.0.0.1:8000");
    assert!(headless.validate().is_ok());
    assert!(headless.verification_enabled() && !headless.recovery_enabled());
    assert_eq!(
        email::canonical("  A+tag@EXAMPLE.test ").unwrap(),
        "a+tag@example.test"
    );
    for invalid in [
        "foo",
        "x@@example.test",
        "user..x@example.test",
        ".user@example.test",
        "user@-example.test",
        "user@example..test",
        "user@example.test\n",
        "user@exam ple.test",
        "한글@example.test",
        "a@localhost",
    ] {
        check_field(email::canonical(invalid), "email", "invalid_email");
    }
}

#[tokio::test]
async fn signup_proof_requires_password_and_commits_exactly_once() -> Result<()> {
    let (_dir, auth) = fixture(
        Accounts::email()
            .signup()
            .password_confirmation()
            .local_mailbox(),
    )
    .await?;
    let address = "new@example.test";
    let password = token()?;
    let request = || auth.request_email_signup("Writer", address, &password, &password);
    assert!(matches!(
        auth.signup("Writer", &password, &password).await,
        Err(Error::Forbidden)
    ));
    request().await?;
    let expired = auth.take_mail().unwrap();
    assert!(expired.is_verification());
    assert!(matches!(
        auth.find_user("Writer").await,
        Err(Error::NotFound)
    ));
    let (hash, stored): (Vec<u8>, String) =
        sqlx::query_as("SELECT token_hash, password_hash FROM nuages_email_proof")
            .fetch_one(auth.pool.sqlite())
            .await?;
    assert!(hex::encode(hash) != expired.token && stored != password);
    sqlx::query("UPDATE nuages_email_proof SET expires_at = unixepoch()")
        .execute(auth.pool.sqlite())
        .await?;
    check_field(
        auth.confirm_email(&expired.token, &password).await,
        "token",
        "invalid_email_token",
    );
    request().await?;
    let replaced = auth.take_mail().unwrap();
    request().await?;
    let current = auth.take_mail().unwrap();
    check_field(
        auth.confirm_email(&replaced.token, &password).await,
        "token",
        "invalid_email_token",
    );
    check_field(
        auth.confirm_email(&current.token, "wrong").await,
        "password",
        "invalid_current_password",
    );
    let (a, b) = tokio::join!(
        auth.confirm_email(&current.token, &password),
        auth.confirm_email(&current.token, &password)
    );
    match (a, b) {
        (Ok(()), denied) | (denied, Ok(())) => check_field(denied, "token", "invalid_email_token"),
        _ => panic!("one ownership proof must create exactly one account"),
    }
    let user = auth.find_user("writer").await?;
    let session = auth.session(None).await?;
    check_field(
        auth.login(&session, "Writer", &password).await,
        "email",
        "invalid_email_credentials",
    );
    let live = auth
        .login(&session, " NEW@Example.Test ", &password)
        .await?;
    assert_eq!(live.actor().unwrap().id, user.id);
    assert_eq!(live.actor().unwrap().username, "Writer");
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM nuages_account_audit WHERE action = 'signup'")
            .fetch_one(auth.pool.sqlite())
            .await?;
    assert_eq!(count, 1);
    Ok(())
}

#[tokio::test]
async fn late_duplicate_or_failed_audit_does_not_create_an_unverified_user() -> Result<()> {
    let (_dir, auth) = fixture(Accounts::email().signup().local_mailbox()).await?;
    let password = token()?;
    let request = || auth.request_email_signup("guest", "guest@example.test", &password, "");
    request().await?;
    let proof = auth.take_mail().unwrap();
    let existing = auth.create_user("Guest", &token()?).await?;
    check_field(
        auth.confirm_email(&proof.token, &password).await,
        "token",
        "invalid_email_token",
    );
    assert_eq!(auth.find_user("guest").await?.id, existing.id);
    auth.request_reset("guest@example.test").await?;
    assert!(auth.take_mail().is_none());
    auth.request_email_signup("other", "other@example.test", &password, "")
        .await?;
    let mail = auth.take_mail().unwrap();
    let db = auth.pool.sqlite();
    sqlx::query(
        "CREATE TRIGGER fail_bind BEFORE INSERT ON nuages_account_audit
                 WHEN NEW.action='login.address_changed' BEGIN SELECT RAISE(ABORT,'audit'); END",
    )
    .execute(db)
    .await?;
    assert!(auth.confirm_email(&mail.token, &password).await.is_err());
    assert!(matches!(
        auth.find_user("other").await,
        Err(Error::NotFound)
    ));
    sqlx::query("DROP TRIGGER fail_bind").execute(db).await?;
    auth.confirm_email(&mail.token, &password).await?;
    Ok(())
}
