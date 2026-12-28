use super::*;
use PasswordProfile::{Argon2id7MiB, Argon2id19MiB, Pbkdf2Sha256};

async fn stored(auth: &Auth, id: i64) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT password_hash FROM nuages_user WHERE id=?")
            .bind(id)
            .fetch_one(auth.pool.sqlite())
            .await?,
    )
}

#[tokio::test]
async fn three_writers_can_share_a_store_and_only_explicit_migrations_change_existing_rows()
-> Result<()> {
    let (_dir, legacy) = fixture(Accounts::username().password_profile(Argon2id19MiB)).await?;
    let compact = Auth::new(
        legacy.pool.clone(),
        Accounts::username().password_profile(Argon2id7MiB),
    )?;
    let pb = Auth::new(
        legacy.pool.clone(),
        Accounts::username().password_profile(Pbkdf2Sha256),
    )?;
    let password = token()?;
    let old = legacy.create_user("legacy", &password).await?;
    let new = compact.create_user("compact", &password).await?;
    let other = pb.create_user("pb", &password).await?;
    let before = stored(&legacy, old.id).await?;
    assert!(before.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    assert!(
        stored(&compact, new.id)
            .await?
            .starts_with("$argon2id$v=19$m=7168,t=5,p=1$")
    );
    assert!(
        stored(&pb, other.id)
            .await?
            .starts_with("$pbkdf2-sha256$i=600000,l=32$")
    );

    let s = compact
        .login(&compact.session(None).await?, "legacy", &password)
        .await?;
    assert!(stored(&legacy, old.id).await? == before);
    legacy.verify_current_password(new.id, &password).await?;
    legacy.verify_current_password(other.id, &password).await?;
    check_field(
        legacy.verify_current_password(other.id, "incorrect").await,
        "password",
        "invalid_current_password",
    );
    let writer = Auth::new(
        legacy.pool.clone(),
        Accounts::username()
            .password_profile(Argon2id7MiB)
            .rehash_from(Argon2id19MiB)
            .rehash_from(Pbkdf2Sha256),
    )?;
    writer.verify_current_password(old.id, &password).await?;
    assert!(stored(&legacy, old.id).await? == before);
    let guest = writer.session(None).await?;
    check_field(
        writer.login(&guest, "legacy", "incorrect").await,
        "username",
        "invalid_credentials",
    );
    assert!(stored(&writer, old.id).await? == before);

    // Force a failure *after* the update, before the new session commits.
    sqlx::query("CREATE TRIGGER stop_issue BEFORE INSERT ON nuages_session WHEN NEW.user_id IS NOT NULL BEGIN SELECT RAISE(ABORT,'issue unavailable'); END")
        .execute(writer.pool.sqlite()).await?;
    assert!(writer.login(&guest, "legacy", &password).await.is_err());
    assert!(stored(&writer, old.id).await? == before);
    sqlx::query("DROP TRIGGER stop_issue")
        .execute(writer.pool.sqlite())
        .await?;
    let updated = writer.login(&guest, "legacy", &password).await?;
    assert_eq!(updated.actor().unwrap().id, old.id);
    let after = stored(&legacy, old.id).await?;
    assert!(after.starts_with("$argon2id$v=19$m=7168,t=5,p=1$"));
    assert!(before.split('$').nth(4) != after.split('$').nth(4));
    assert!(legacy.existing_session(s.token()).await?.is_some());
    legacy
        .login(&legacy.session(None).await?, "legacy", &password)
        .await?;
    assert!(stored(&legacy, old.id).await? == after);

    let mut lock = legacy.pool.begin_write().await?;
    assert!(
        !legacy
            .lock_login_credential(&mut lock, old.id, 1, &before)
            .await?
    );
    assert!(
        legacy
            .lock_login_credential(&mut lock, old.id, 1, &after)
            .await?
    );
    assert!(
        !legacy
            .lock_login_credential(&mut lock, old.id, 2, &after)
            .await?
    );
    lock.rollback().await?;
    writer
        .login(&writer.session(None).await?, "pb", &password)
        .await?;
    assert!(
        stored(&writer, other.id)
            .await?
            .starts_with("$argon2id$v=19$m=7168,t=5,p=1$")
    );
    Ok(())
}

#[tokio::test]
async fn reset_and_first_password_follow_the_writer_including_passwordless_accounts() -> Result<()>
{
    let (_dir, auth) = fixture(
        Accounts::username()
            .password_profile(Pbkdf2Sha256)
            .local_mailbox(),
    )
    .await?;
    let mut tx = auth.pool.begin_write().await?;
    let actor = auth
        .insert_user(
            &mut tx,
            "owner".to_owned(),
            credentials::NO_PASSWORD.to_owned(),
            "signup",
        )
        .await?;
    tx.commit().await?;
    let guest = auth.session(None).await?;
    check_field(
        auth.login(&guest, "owner", "no password").await,
        "username",
        "invalid_credentials",
    );
    check_field(
        auth.login(&guest, "missing", "no password").await,
        "username",
        "invalid_credentials",
    );
    auth.set_verified_email(actor.id, "owner@example.test")
        .await?;
    auth.request_reset("owner").await?;
    let letter = auth.take_mail().unwrap();
    let pw = token()?;
    auth.reset_password(&letter.token, &pw, &pw).await?;
    assert!(
        stored(&auth, actor.id)
            .await?
            .starts_with("$pbkdf2-sha256$i=600000,l=32$")
    );
    let mut conn = auth.pool.acquire().await?;
    assert!(auth.local_login_on(&mut conn, actor.id).await?);
    drop(conn);
    auth.login(&guest, "owner", &pw).await?;
    Ok(())
}

mod failures;
