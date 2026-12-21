use super::*;

#[tokio::test]
async fn fresh_provider_proof_is_not_a_password_and_key_consumption_is_atomic() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let app = start(root.path(), server.accounts(), false).await?;
    let password = token()?;
    app.auth()?.create_user("Octo", &password).await?;
    let mut owner = local(&app, "Octo", &password).await?;
    let mut link = proof(&server, &mut owner, "link").await?;
    link["password"] = password.clone().into();
    owner.post_json(CONFIRM, link).await?.expect_status(204);
    let mut signed = local(&app, "Octo", &password).await?;
    let reauth = proof(&server, &mut signed, "reauth").await?;
    let mut changed = reauth.clone();
    changed["action"] = "link".into();
    changed["password"] = password.clone().into();
    signed.post_json(CONFIRM, changed).await?.expect_status(422);
    signed.post_json(CONFIRM, reauth).await?.expect_status(204);

    let list = "/api/auth/methods/";
    let issue = "/api/auth/recovery-key/";
    let recover = "/api/auth/recover/";
    let methods = signed.get(list).await?.expect_status(200).json()?;
    assert_eq!(methods["has_password"], true);
    assert_eq!(methods["providers"][0]["can_unlink"], true);
    signed.post_json(issue, json!({})).await?.expect_status(422);
    let issued = signed
        .post_json(issue, json!({"password":password}))
        .await?
        .expect_status(200)
        .json()?;
    let key = issued["recovery_key"].as_str().unwrap();
    let db = app.auth()?.pool.sqlite();
    let saved: Vec<u8> = sqlx::query_scalar("SELECT verifier FROM nuages_social_recovery")
        .fetch_one(db)
        .await?;
    assert!(saved.len() == 32 && hex::encode(saved) != key);
    let new = token()?;
    let body = json!({"recovery_key":key,"password":new,"password_confirm":new});
    sqlx::query("CREATE TRIGGER no_recovery BEFORE INSERT ON nuages_account_audit WHEN NEW.action='recovery_key.used' BEGIN SELECT RAISE(ABORT,'audit failed'); END").execute(db).await?;
    let mut other = app.client();
    assert!(other.post_json(recover, body.clone()).await?.status() >= 500);
    signed.get(list).await?.expect_status(200);
    sqlx::query("DROP TRIGGER no_recovery").execute(db).await?;
    let mut racing = app.client();
    let (a, b) = tokio::join!(
        other.post_json(recover, body.clone()),
        racing.post_json(recover, body)
    );
    let mut results = [a?.status(), b?.status()];
    results.sort();
    assert_eq!(results, [204, 422]);
    signed.get(list).await?.expect_status(401);
    local(&app, "Octo", &new).await?;
    Ok(())
}

#[tokio::test]
async fn only_the_issuing_site_reports_the_key_and_other_browser_accounts_survive_recovery()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let app = start(root.path(), server.accounts(), false).await?;
    let auth = app.auth()?;
    let password = token()?;
    auth.create_user("Owner", &password).await?;
    auth.create_user("Other", &password).await?;
    let guest = auth.session(None).await?;
    let owner = auth.login(&guest, "Owner", &password).await?;
    let original = auth.access(ORIGIN, &owner);
    let moved = auth.access("https://moved.example.test", &owner);
    let key = original.rotate_key(Some(&password)).await?;
    assert_eq!(json!(original.methods().await?)["has_recovery_key"], true);
    assert_eq!(json!(moved.methods().await?)["has_recovery_key"], false);
    let next = token()?;
    assert!(matches!(
        moved.recover(&key, &next, &next).await,
        Err(Error::Validation(_))
    ));
    let mut other = local(&app, "Other", &password).await?;
    let csrf = other.csrf().await?;
    let result = other
        .post_json(
            "/api/auth/recover/",
            json!({
                "recovery_key":key,"password":next,"password_confirm":next
            }),
        )
        .await?
        .expect_status(204);
    assert!(result.header("set-cookie").is_none());
    let active = other.get(SESSION).await?.json()?;
    assert!(active["csrf"] == csrf && active["user"]["username"] == "Other");
    assert!(auth.existing_session(owner.token()).await?.is_none());
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nuages_social_recovery_site")
        .fetch_one(auth.pool.sqlite())
        .await?;
    assert_eq!(count, 0);
    Ok(())
}
