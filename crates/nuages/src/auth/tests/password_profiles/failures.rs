use super::super::*;

#[test]
fn delegated_limits_require_a_deployment_check_and_local_windows_must_be_nonzero() -> Result<()> {
    for (max, seconds) in [(0, 120), (1, 0)] {
        assert!(
            Accounts::username()
                .login_failure_limit(max, seconds)
                .validate()
                .is_err()
        );
    }
    let dir = tempfile::tempdir()?;
    let warned = |accounts: Accounts, deploy| {
        crate::App::new("Desk")
            .accounts(accounts)
            .inspect_settings(dir.path().to_owned(), deploy)
            .0
            .iter()
            .any(|check| check.code() == "nuages.deploy.login_limit" && !check.is_error())
    };
    let external = Accounts::username().external_login_limit();
    assert!(!warned(external.clone(), false));
    assert!(warned(external.clone(), true));
    assert!(!warned(external.login_failure_limit(1, 300), true));
    assert!(!warned(Accounts::username(), true));
    Ok(())
}

#[tokio::test]
async fn default_uses_the_existing_window_but_success_neither_spends_nor_resets_it() -> Result<()> {
    let (_dir, auth) = fixture(Accounts::username()).await?;
    let pw = token()?;
    auth.create_user("reader", &pw).await?;
    let guest = auth.session(None).await?;
    let key = digest("login", "reader");
    // A database from an earlier release may already contain a live count.
    sqlx::query(
        "INSERT INTO nuages_attempt (subject,attempts,retry_at) VALUES (?,9,unixepoch()+300)",
    )
    .bind(key.as_slice())
    .execute(auth.pool.sqlite())
    .await?;
    auth.login(&guest, " READER ", &pw).await?;
    // Explicit defaults and a tighter recovery budget both leave the
    // existing login window at nine failures.
    for settings in [
        Accounts::username().account_action_limit(1, 120),
        Accounts::username()
            .login_failure_limit(10, 300)
            .account_action_limit(10, 300),
    ] {
        let other = Auth::new(auth.pool.clone(), settings)?;
        other
            .login(&other.session(None).await?, "reader", &pw)
            .await?;
    }
    let next = auth.session(None).await?;
    check_field(
        auth.login(&next, "reader", "wrong").await,
        "username",
        "invalid_credentials",
    );
    let before = auth.password_snapshot().completed;
    assert!(matches!(
        auth.login(&next, "Reader", &pw).await,
        Err(Error::RateLimited(1..=300))
    ));
    assert_eq!(auth.password_snapshot().completed, before);
    sqlx::query("UPDATE nuages_attempt SET retry_at=unixepoch()")
        .execute(auth.pool.sqlite())
        .await?;
    auth.login(&next, "reader", &pw).await?;
    Ok(())
}

#[tokio::test]
async fn parallel_failures_debit_one_shared_normalized_budget_across_services() -> Result<()> {
    let (_dir, first) = fixture(Accounts::username().login_failure_limit(1, 120)).await?;
    let second = Auth::new(first.pool.clone(), first.config().clone())?;
    let a = first.session(None).await?;
    let b = second.session(None).await?;
    let (left, right) = tokio::join!(
        first.login(&a, " missing ", "wrong"),
        second.login(&b, "MISSING", "wrong")
    );
    let mut statuses = [left, right].map(|outcome| outcome.err().unwrap().status());
    statuses.sort();
    assert_eq!(statuses, [422, 429]);
    let attempts: i64 = sqlx::query_scalar("SELECT attempts FROM nuages_attempt WHERE subject=?")
        .bind(digest("login", "missing").as_slice())
        .fetch_one(first.pool.sqlite())
        .await?;
    assert_eq!(attempts, 1);
    assert!(matches!(
        first.login(&a, "Missing", "wrong").await,
        Err(Error::RateLimited(1..=120))
    ));
    check_field(
        first.login(&a, "other", "wrong").await,
        "username",
        "invalid_credentials",
    );
    Ok(())
}

#[tokio::test]
async fn delegating_login_preserves_recovery_limits() -> Result<()> {
    let (_dir, external) = fixture(
        Accounts::username()
            .external_login_limit()
            .account_action_limit(1, 120)
            .local_mailbox(),
    )
    .await?;
    let pw = token()?;
    external.create_user("reader", &pw).await?;
    let guest = external.session(None).await?;
    for _ in 0..2 {
        check_field(
            external.login(&guest, "reader", "wrong").await,
            "username",
            "invalid_credentials",
        );
    }
    external.login(&guest, "reader", &pw).await?;
    let local = Auth::new(
        external.pool.clone(),
        Accounts::username().login_failure_limit(1, 120),
    )?;
    // No local login debit was recorded during delegation.
    local
        .login(&local.session(None).await?, "reader", &pw)
        .await?;
    external.request_reset("reader").await?;
    assert!(matches!(
        external.request_reset("READER").await,
        Err(Error::RateLimited(_))
    ));
    Ok(())
}
