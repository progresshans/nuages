use super::super::*;

#[test]
fn deployment_distinguishes_unset_local_and_delegated_limits() -> Result<()> {
    for (max, seconds) in [(0, 120), (1, 0)] {
        assert!(
            Accounts::username()
                .login_failure_limit(max, seconds)
                .validate()
                .is_err()
        );
    }
    let dir = tempfile::tempdir()?;
    let warnings = |app: crate::App, deploy| {
        app.inspect_settings(dir.path().to_owned(), deploy)
            .0
            .into_iter()
            .filter(|check| {
                !check.is_error() && check.code().starts_with("nuages.deploy.login_limit")
            })
            .map(|check| check.code())
            .collect::<Vec<_>>()
    };
    let app = |accounts| crate::App::new("Desk").accounts(accounts);
    assert!(warnings(crate::App::new("Without accounts"), true).is_empty());
    for unset in [Accounts::default(), Accounts::username(), Accounts::email()] {
        assert!(warnings(app(unset.clone()), false).is_empty());
        assert_eq!(
            warnings(app(unset.clone()), true),
            ["nuages.deploy.login_limit_unset"]
        );
        let local = unset.login_failure_limit(3, 120);
        assert!(warnings(app(local.clone()), true).is_empty());
        let external = local.external_login_limit();
        assert!(warnings(app(external.clone()), false).is_empty());
        assert_eq!(
            warnings(app(external.clone()), true),
            ["nuages.deploy.login_limit"]
        );
        assert!(warnings(app(external.login_failure_limit(1, 300)), true).is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn password_failures_without_opt_in_do_not_create_or_consume_a_budget() -> Result<()> {
    for (settings, name, field, code) in [
        (
            Accounts::default(),
            "reader",
            "username",
            "invalid_credentials",
        ),
        (
            Accounts::email(),
            "reader@example.test",
            "email",
            "invalid_email_credentials",
        ),
    ] {
        let (_dir, auth) = fixture(settings.account_action_limit(1, 120)).await?;
        let guest = auth.session(None).await?;
        check_field(auth.login(&guest, name, "wrong").await, field, code);
        let key = digest("login", name);
        let count = || {
            sqlx::query_scalar::<_, i64>(
                "SELECT coalesce(sum(attempts),0) FROM nuages_attempt WHERE subject=?",
            )
            .bind(key.as_slice())
            .fetch_one(auth.pool.sqlite())
        };
        assert_eq!(count().await?, 0);

        // A rolling deployment may still have a full window left by a
        // service that opts in. An unset service must leave it untouched.
        sqlx::query(
            "INSERT INTO nuages_attempt (subject,attempts,retry_at) VALUES (?,10,unixepoch()+300)",
        )
        .bind(key.as_slice())
        .execute(auth.pool.sqlite())
        .await?;
        let pw = token()?;
        let reader = auth.create_user("reader", &pw).await?;
        if auth.config().email_login() {
            auth.set_verified_email(reader.id, name).await?;
        }
        check_field(auth.login(&guest, name, "wrong").await, field, code);
        auth.login(&guest, name, &pw).await?;
        assert_eq!(count().await?, 10);
        let local = Auth::new(
            auth.pool.clone(),
            auth.config().clone().login_failure_limit(10, 300),
        )?;
        assert!(matches!(
            local.login(&local.session(None).await?, name, &pw).await,
            Err(Error::RateLimited(1..=300))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn local_failure_limit_preserves_existing_windows_without_charging_success() -> Result<()> {
    let (_dir, auth) = fixture(Accounts::username().login_failure_limit(10, 300)).await?;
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
        Accounts::username()
            .account_action_limit(1, 120)
            .login_failure_limit(10, 300),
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
