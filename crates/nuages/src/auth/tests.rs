use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tempfile::TempDir;

use super::*;

mod api_tokens;
mod email_login;
mod password_profiles;
#[cfg(feature = "mfa")]
mod staff_mfa;

async fn fixture(accounts: Accounts) -> Result<(TempDir, Auth)> {
    let dir = tempfile::tempdir()?;
    let opts = SqliteConnectOptions::new()
        .filename(dir.path().join("accounts.db"))
        .create_if_missing(true)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(opts)
        .await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(accounts.schema()?))
        .execute(&pool)
        .await?;
    if accounts.email_login() {
        sqlx::raw_sql(EMAIL_SCHEMA).execute(&pool).await?;
    }
    Ok((dir, Auth::new(pool.into(), accounts)?))
}

fn check_field<T>(result: Result<T>, field: &str, code: &str) {
    let Err(Error::Validation(errors)) = result else {
        panic!("expected a validation error")
    };
    assert!(errors.iter().any(|e| e.code == code && e.path == [field]));
}

async fn actor(auth: &Auth, session: &Session) -> Result<Actor> {
    let mut tx = auth.pool.begin_write().await?;
    auth.actor_on(&mut tx, session).await
}

#[tokio::test]
async fn signup_validates_and_rolls_back_on_required_audit_failure() -> Result<()> {
    let (_dir, auth) = fixture(Accounts::default().identifier(|s| s.trim().to_lowercase())).await?;
    let password = token()?;
    check_field(
        auth.signup("Writer", &password, "").await,
        "password_confirm",
        "password_mismatch",
    );
    check_field(
        auth.signup("Writer", "짧음", "짧음").await,
        "password",
        "password_too_short",
    );
    assert_ne!(
        message("password_mismatch", true),
        message("password_mismatch", false)
    );
    assert!(matches!(
        auth.find_user("writer").await,
        Err(Error::NotFound)
    ));
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nuages_account_audit")
        .fetch_one(auth.pool.sqlite())
        .await?;
    assert_eq!(total, 0);

    let account = auth.signup(" Writer ", &password, &password).await?;
    assert_eq!(account.key_for::<crate::User>().unwrap().get(), account.id);
    assert_eq!(
        serde_json::to_value(&account)?,
        serde_json::json!({"username":"writer", "id":account.id.to_string()})
    );
    let stored: String = sqlx::query_scalar("SELECT password_hash FROM nuages_user")
        .fetch_one(auth.pool.sqlite())
        .await?;
    assert!(stored.starts_with("$argon2id$v=19$m=7168,t=5,p=1$") && !stored.contains(&password));
    assert!(matches!(
        auth.create_user("WRITER", &password).await,
        Err(Error::Duplicate)
    ));
    sqlx::query(
        "CREATE TRIGGER reject_audit BEFORE INSERT ON nuages_account_audit
                 BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END",
    )
    .execute(auth.pool.sqlite())
    .await?;
    assert!(auth.signup("other", &password, &password).await.is_err());
    assert!(matches!(
        auth.find_user("other").await,
        Err(Error::NotFound)
    ));
    assert!(auth.set_staff(account.id, true).await.is_err());
    assert!(!auth.find_user("Writer").await?.is_staff());
    Ok(())
}

async fn reader(auth: &Auth, session: &Session) -> Result<Actor> {
    let mut tx = auth.pool.begin().await?;
    auth.reader_on(&mut tx, session).await
}

#[tokio::test]
async fn unchanged_session_deadline_needs_no_writer_but_an_earlier_idle_limit_is_renewed()
-> Result<()> {
    // Equal lifetimes exercise the same no-op as two requests in one second
    // without depending on the wall clock at a second boundary.
    let (_dir, auth) = fixture(Accounts::username().session_lifetime(3600, 3600)).await?;
    let live = auth.session(None).await?;
    let writer = auth.pool.begin_write().await?;
    let resumed = auth
        .existing_session(live.token())
        .await?
        .ok_or(Error::LoginRequired)?;
    resumed.verify_csrf(live.csrf())?;
    writer.rollback().await?;

    let shorter = Auth::new(
        auth.pool.clone(),
        auth.config().clone().session_lifetime(600, 3600),
    )?;
    assert!(shorter.existing_session(live.token()).await?.is_some());
    let deadlines = || {
        sqlx::query_as::<_, (i64, i64)>("SELECT idle_until, expires_at FROM nuages_session")
            .fetch_one(auth.pool.sqlite())
    };
    let (early, absolute) = deadlines().await?;
    assert!(early < absolute);
    assert!(auth.existing_session(live.token()).await?.is_some());
    assert_eq!(deadlines().await?, (absolute, absolute));
    Ok(())
}

#[tokio::test]
async fn session_rotation_and_live_group_revocation() -> Result<()> {
    let (_dir, auth) = fixture(Accounts::username()).await?;
    let password = token()?;
    assert!(matches!(
        auth.signup("e", &password, &password).await,
        Err(Error::Forbidden)
    ));
    let id = auth.create_user("e", &password).await?.id;
    let anon = auth.session(None).await?;
    let ordinary = auth.login(&anon, "E", &password).await?;
    assert!(ordinary.token() != anon.token());
    assert!(matches!(
        ordinary.verify_csrf(anon.csrf()),
        Err(Error::Csrf)
    ));
    assert!(auth.session(Some(anon.token())).await?.actor().is_none());
    let mut forged = ordinary.token().to_owned();
    forged.replace_range(63.., if forged.ends_with('0') { "1" } else { "0" });
    assert!(auth.existing_session(&forged).await?.is_none());
    assert!(auth.existing_session("not-a-token").await?.is_none());
    let restored = auth.session(Some(ordinary.token())).await?;
    restored.verify_csrf(ordinary.csrf())?;
    let cookie = cookie_value(Some(&ordinary), true);
    assert!(
        cookie.starts_with("__Host-") && cookie.contains("Secure") && cookie.contains("HttpOnly")
    );
    assert!(!cookie_value(Some(&ordinary), false).contains("Secure"));
    assert!(cookie_value(None, true).contains("Max-Age=0"));

    auth.set_staff(id, true).await?;
    assert!(matches!(
        actor(&auth, &ordinary).await,
        Err(Error::LoginRequired)
    ));
    auth.set_membership(id, "editors", true).await?;
    let staff = auth
        .login(&auth.session(None).await?, "e", &password)
        .await?;
    let before = actor(&auth, &staff).await?;
    assert!(before.is_staff() && !before.can("board.publish"));
    auth.set_permission("editors", "board.publish", true)
        .await?;
    assert!(matches!(
        actor(&auth, &staff).await,
        Err(Error::LoginRequired)
    ));
    let editor = auth
        .login(&auth.session(None).await?, "e", &password)
        .await?;
    auth.set_permission("editors", "board.publish", true)
        .await?;
    let after = actor(&auth, &editor).await?;
    assert!(after.is_staff() && after.can("board.publish"));
    let writer = auth.pool.begin_write().await?;
    assert!(reader(&auth, &editor).await?.can("board.publish"));
    writer.rollback().await?;
    auth.set_permission("editors", "board.publish", false)
        .await?;
    assert!(matches!(
        actor(&auth, &editor).await,
        Err(Error::LoginRequired)
    ));
    assert!(matches!(
        reader(&auth, &editor).await,
        Err(Error::LoginRequired)
    ));
    auth.set_staff(id, false).await?;
    auth.set_permission("editors", "board.publish", true)
        .await?;
    let publisher = auth
        .login(&auth.session(None).await?, "e", &password)
        .await?;
    let publisher_actor = actor(&auth, &publisher).await?;
    assert!(!publisher_actor.is_staff() && publisher_actor.can("board.publish"));
    auth.set_membership(id, "editors", false).await?;
    assert!(matches!(
        actor(&auth, &publisher).await,
        Err(Error::LoginRequired)
    ));
    auth.set_active(id, false).await?;
    check_field(
        auth.login(&auth.session(None).await?, "e", &password).await,
        "username",
        "invalid_credentials",
    );
    Ok(())
}

#[tokio::test]
async fn shared_attempt_budget_does_not_distinguish_missing_accounts() -> Result<()> {
    let (_dir, auth) = fixture(
        Accounts::default()
            .local_mailbox()
            .login_failure_limit(1, 120)
            .account_action_limit(1, 120),
    )
    .await?;
    let other = Auth::new(auth.pool.clone(), auth.config().clone())?;
    auth.create_user("known", &token()?).await?;
    let anon = auth.session(None).await?;
    for name in ["known", "unknown"] {
        check_field(
            auth.login(&anon, name, "").await,
            "username",
            "invalid_credentials",
        );
        assert!(matches!(
            other.login(&anon, &name.to_uppercase(), "").await,
            Err(Error::RateLimited(1..=120))
        ));
        auth.request_reset(name).await?;
        assert!(matches!(
            other.request_reset(name).await,
            Err(Error::RateLimited(1..=120))
        ));
    }
    sqlx::query("UPDATE nuages_attempt SET retry_at = unixepoch()")
        .execute(auth.pool.sqlite())
        .await?;
    let (one, two) = tokio::join!(auth.request_reset("known"), other.request_reset("KNOWN"));
    assert!(matches!(
        (one, two),
        (Ok(()), Err(Error::RateLimited(_))) | (Err(Error::RateLimited(_)), Ok(()))
    ));
    assert!(auth.take_mail().is_none() && other.take_mail().is_none());
    Ok(())
}

#[tokio::test]
async fn reset_only_reaches_verified_recipient_and_consumes_once_across_connections() -> Result<()>
{
    let (_dir, auth) = fixture(Accounts::default().local_mailbox()).await?;
    let old = token()?;
    let id = auth.create_user("author", &old).await?.id;
    auth.request_reset("author").await?;
    auth.request_reset("missing").await?;
    assert!(auth.take_mail().is_none());
    auth.set_verified_email(id, "author@example.test").await?;
    let first = auth
        .login(&auth.session(None).await?, "author", &old)
        .await?;
    let second = auth
        .login(&auth.session(None).await?, "author", &old)
        .await?;
    auth.logout(&first).await?;
    assert!(matches!(
        actor(&auth, &first).await,
        Err(Error::LoginRequired)
    ));
    assert_eq!(actor(&auth, &second).await?.id, id);

    auth.request_reset("author").await?;
    let expired = auth.take_mail().expect("verified recipient");
    assert_eq!(expired.to, "author@example.test");
    sqlx::query("UPDATE nuages_reset SET expires_at = unixepoch()")
        .execute(auth.pool.sqlite())
        .await?;
    let new = token()?;
    check_field(
        auth.reset_password(&expired.token, &new, &new).await,
        "token",
        "invalid_reset_token",
    );
    auth.request_reset("author").await?;
    let mail = auth.take_mail().expect("second request");
    let stored: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM nuages_reset")
        .fetch_one(auth.pool.sqlite())
        .await?;
    assert!(hex::encode(stored) != mail.token);
    let (one, two) = tokio::join!(
        auth.reset_password(&mail.token, &new, &new),
        auth.reset_password(&mail.token, &new, &new)
    );
    match (one, two) {
        (Ok(()), err) | (err, Ok(())) => check_field(err, "token", "invalid_reset_token"),
        _ => panic!("one reset must commit"),
    }
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM nuages_account_audit WHERE action = 'password.reset'",
    )
    .fetch_one(auth.pool.sqlite())
    .await?;
    assert_eq!(events, 1);
    assert!(matches!(
        actor(&auth, &second).await,
        Err(Error::LoginRequired)
    ));
    assert!(matches!(
        reader(&auth, &second).await,
        Err(Error::LoginRequired)
    ));
    let anon = auth.session(None).await?;
    check_field(
        auth.login(&anon, "author", &old).await,
        "username",
        "invalid_credentials",
    );
    let logged_in = auth.login(&anon, "author", &new).await?;
    sqlx::query("UPDATE nuages_session SET idle_until = unixepoch() WHERE user_id = ?")
        .bind(id)
        .execute(auth.pool.sqlite())
        .await?;
    assert!(matches!(
        actor(&auth, &logged_in).await,
        Err(Error::LoginRequired)
    ));
    assert!(matches!(
        reader(&auth, &logged_in).await,
        Err(Error::LoginRequired)
    ));
    assert!(
        auth.session(Some(logged_in.token()))
            .await?
            .actor()
            .is_none()
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn development_mail_is_private_and_uses_configured_route() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let mail = dir.path().join("mail");
    let (_db, auth) = fixture(
        Accounts::username()
            .local_mailbox()
            .reset_url("https://frontend.example.test/account/confirm/")
            .for_cli(mail.clone()),
    )
    .await?;
    auth.request_reset("missing").await?;
    assert_eq!(std::fs::read_dir(&mail)?.count(), 0);
    let id = auth.create_user("author", &token()?).await?.id;
    auth.set_verified_email(id, "author@example.test").await?;
    auth.request_reset("author").await?;
    let entry = std::fs::read_dir(&mail)?.next().expect("one message")?;
    assert_eq!(entry.metadata()?.permissions().mode() & 0o077, 0);
    assert!(
        std::fs::read_to_string(entry.path())?
            .contains("https://frontend.example.test/account/confirm/?token=")
    );
    std::fs::set_permissions(&mail, std::fs::Permissions::from_mode(0o755))?;
    assert!(Auth::new(auth.pool.clone(), auth.config().clone()).is_err());
    Ok(())
}

#[tokio::test]
async fn provisioning_failure_does_not_leave_a_staff_or_group_grant() -> Result<()> {
    let (_dir, auth) = fixture(Accounts::username()).await?;
    let id = auth.create_user("editor", &token()?).await?.id;
    sqlx::query(
        "CREATE TRIGGER reject_membership BEFORE INSERT ON nuages_membership
                 BEGIN SELECT RAISE(ABORT, 'membership unavailable'); END",
    )
    .execute(auth.pool.sqlite())
    .await?;
    assert!(
        auth.provision_staff(id, "editors", "board.publish")
            .await
            .is_err()
    );
    assert!(!auth.find_user("editor").await?.is_staff());
    let grants: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nuages_permission")
        .fetch_one(auth.pool.sqlite())
        .await?;
    assert_eq!(grants, 0);
    sqlx::query("DROP TRIGGER reject_membership")
        .execute(auth.pool.sqlite())
        .await?;
    auth.provision_staff(id, "editors", "board.publish").await?;
    let user = auth.find_user("editor").await?;
    assert!(user.is_staff() && user.can("board.publish"));
    Ok(())
}

#[tokio::test]
async fn grant_rename_rolls_back_grants_sessions_and_audit_together() -> Result<()> {
    let (_dir, auth) = fixture(Accounts::username()).await?;
    let password = token()?;
    let user = auth.create_user("manager", &password).await?;
    auth.provision_staff(user.id, "team", "legacy.Post.view")
        .await?;
    let session = auth
        .login(&auth.session(None).await?, "manager", &password)
        .await?;
    let pool = auth.pool.sqlite();
    let entries = || {
        sqlx::query_as::<_, (String, String)>(
        "SELECT permission,action FROM nuages_account_audit WHERE permission IS NOT NULL ORDER BY id"
    ).fetch_all(pool)
    };
    let before = entries().await?;
    let transfer = || async {
        auth.config()
            .transfer_grants(
                auth.pool.begin_write().await?,
                2,
                "legacy.Post",
                "desk.Notice",
                true,
            )
            .await
    };
    sqlx::query(
        "CREATE TRIGGER reject_transfer BEFORE INSERT ON nuages_account_audit
         WHEN NEW.permission='desk.Notice.view'
         BEGIN SELECT RAISE(ABORT, 'unavailable'); END",
    )
    .execute(pool)
    .await?;
    assert!(transfer().await.is_err());
    assert_eq!(entries().await?, before);
    let actor = auth.existing_session(session.token()).await?.unwrap();
    assert!(actor.actor().unwrap().can("legacy.Post.view"));
    assert!(!actor.actor().unwrap().can("desk.Notice.view"));
    sqlx::query("DROP TRIGGER reject_transfer")
        .execute(pool)
        .await?;
    assert!(transfer().await?.applied);
    assert!(auth.existing_session(session.token()).await?.is_none());
    let mut expected = before;
    expected.push(("legacy.Post.view".into(), "permission.revoked".into()));
    expected.push(("desk.Notice.view".into(), "permission.granted".into()));
    assert_eq!(entries().await?, expected);
    assert!(!transfer().await?.applied);
    assert_eq!(entries().await?, expected);

    // A legacy direct group with no owner cannot be adopted.
    sqlx::query(
        "INSERT INTO nuages_permission (group_name,permission) VALUES ('@nuages/staff/21','legacy.Post.view')"
    ).execute(pool).await?;
    assert!(matches!(transfer().await, Err(Error::Constraint)));
    Ok(())
}

#[tokio::test]
async fn alternate_identity_applies_to_sessions_grants_and_recovery() -> Result<()> {
    use crate::data::Entity;

    struct Member;
    impl Entity for Member {
        const TABLE: &'static str = "members";
        const COLUMNS: &'static [&'static str] = &["id", "username"];
    }
    struct Unregistered;
    impl Entity for Unregistered {
        const TABLE: &'static str = Member::TABLE;
        const COLUMNS: &'static [&'static str] = Member::COLUMNS;
    }

    let config = Accounts::default().user_model::<Member>().local_mailbox();
    let (_dir, auth) = fixture(config).await?;
    let default_table: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = ?)")
            .bind(crate::User::TABLE)
            .fetch_one(auth.pool.sqlite())
            .await?;
    assert!(!default_table);
    let name = "Kim's nuages_user";
    let password = token()?;
    let user = auth.signup(name, &password, &password).await?;
    let key = user.key_for::<Member>().expect("configured marker");
    assert_eq!(key.get(), user.id);
    assert!(user.key_for::<crate::User>().is_none());
    assert!(user.key_for::<Unregistered>().is_none());
    assert_eq!(auth.find_user(name).await?.key_for::<Member>(), Some(key));
    auth.set_verified_email(user.id, "member@example.test")
        .await?;
    auth.provision_staff(user.id, "team", "publish").await?;
    let live = auth
        .login(&auth.session(None).await?, name, &password)
        .await?;
    let active = actor(&auth, &live).await?;
    assert_eq!(active.key_for::<Member>(), Some(key));
    assert!(active.is_staff() && active.can("publish"));
    auth.request_reset(name).await?;
    let mail = auth.take_mail().expect("member recovery");
    let changed = token()?;
    auth.reset_password(&mail.token, &changed, &changed).await?;
    assert!(auth.existing_session(live.token()).await?.is_none());
    let fresh = auth
        .login(&auth.session(None).await?, name, &changed)
        .await?;
    auth.set_permission("team", "publish", false).await?;
    assert!(auth.existing_session(fresh.token()).await?.is_none());
    auth.set_active(user.id, false).await?;
    auth.request_reset(name).await?;
    assert!(auth.take_mail().is_none());
    Ok(())
}

#[test]
fn account_model_rejects_untrusted_names_framework_tables_and_secret_columns() {
    macro_rules! rejected {
        ($table:literal, $columns:expr) => {{
            struct Invalid;
            impl crate::data::Entity for Invalid {
                const TABLE: &'static str = $table;
                const COLUMNS: &'static [&'static str] = $columns;
            }
            assert!(matches!(
                Accounts::default().user_model::<Invalid>().schema(),
                Err(Error::Schema(_))
            ));
        }};
    }
    const PUBLIC: &[&str] = &["id", "username"];
    rejected!("", PUBLIC);
    rejected!("9members", PUBLIC);
    rejected!("members.other", PUBLIC);
    rejected!("members\";", PUBLIC);
    rejected!("Nuages_User", PUBLIC);
    rejected!("nuages_membership", PUBLIC);
    rejected!("SQLITE_master", PUBLIC);
    rejected!("pragma_foreign_key_list", PUBLIC);
    rejected!("members", &["id", "username", "password_hash"]);
    rejected!("members", &["id", "email"]);
    struct UuidAccount;
    impl crate::data::Entity for UuidAccount {
        const TABLE: &'static str = "members";
        const KEY_KIND: crate::data::Kind = crate::data::Kind::UuidKey;
        const COLUMNS: &'static [&'static str] = PUBLIC;
    }
    assert!(matches!(
        Accounts::default().user_model::<UuidAccount>().validate(),
        Err(Error::Schema(_))
    ));
}

#[test]
fn recovery_configuration_is_pure_and_rejects_unsafe_links() -> Result<()> {
    let accounts = Accounts::default().local_mailbox();
    assert!(
        accounts
            .clone()
            .for_web(true, "http://127.0.0.1:8000")
            .recovery_enabled()
    );
    assert!(
        !accounts
            .clone()
            .for_web(false, "http://127.0.0.1:8000")
            .recovery_enabled()
    );
    for url in [
        "/account/new-password/",
        "https://frontend.example.test/set-password",
        "http://localhost:5173/recover",
        "http://[::1]:8080/recover",
    ] {
        let config = accounts
            .clone()
            .reset_url(url)
            .for_web(false, "http://127.0.0.1:8000");
        config.validate()?;
        assert!(config.recovery_enabled());
    }
    for invalid in [
        "",
        "relative",
        "//host/confirm",
        "/path?next=/other",
        "/path#fragment",
        "/path/%ZZ",
        "/bad\\path",
        "https://",
        "https://:443/reset",
        "https://example.test:70000/reset",
        "https://trusted.example@other.test/reset",
        "https://.example.test/reset",
        "http://example.test/reset",
        "https://example.test/reset\r\n",
        "javascript:alert(1)",
    ] {
        assert!(
            accounts
                .clone()
                .reset_url(invalid)
                .for_web(false, "http://127.0.0.1:8000")
                .validate()
                .is_err()
        );
    }
    for config in [
        Accounts::default().min_password_chars(0),
        Accounts::default().password_capacity(0, 8),
        Accounts::default().account_action_limit(0, 60),
        Accounts::default()
            .external_login_limit()
            .account_action_limit(1, 0),
        Accounts::default().reset_lifetime(0),
    ] {
        assert!(config.validate().is_err());
    }
    Ok(())
}
