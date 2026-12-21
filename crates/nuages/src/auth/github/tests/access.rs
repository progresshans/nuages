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
