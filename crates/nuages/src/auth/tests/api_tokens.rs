use super::*;
use crate::{App, Context, Route};
use serde_json::json;

fn read() -> Route {
    Route::get(
        "scan.inspect",
        "/inspect/",
        || json!({"type":"string"}),
        |ctx: Context| async move { ctx.json(&ctx.require_user()?.username) },
    )
    .api_token()
}

#[test]
fn no_implicit_token_surface_or_browser_grants() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = || App::new("Gate").accounts(Accounts::username().api_tokens("gate"));
    for invalid in [
        App::new("Gate")
            .accounts(Accounts::username())
            .route(read()),
        App::new("Gate")
            .accounts(Accounts::username().api_tokens(""))
            .route(read()),
        app().route(read().public()),
        app().route(
            Route::page("page", "/page/", |_: Context| async {
                Err(Error::Forbidden)
            })
            .api_token(),
        ),
        app().route(read()).cors(
            "https://client.example.test",
            &["scan.inspect"],
            &["authorization"],
        ),
    ] {
        assert!(matches!(
            invalid.project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn username_site_checks_the_whole_secret_expiry_and_transactional_audit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = App::new("Gate")
        .accounts(Accounts::username().api_tokens("gate"))
        .route(read())
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let auth = app.auth()?;
    let id = auth.create_user("operator", &token()?).await?.id;
    let db = auth.pool.sqlite();
    let issued = auth.issue_api_token(id, &["scan.inspect"], 60).await?;
    let handle = issued.id().to_owned();
    let (selector, verifier, expiry): (Vec<u8>, Vec<u8>, i64) =
        sqlx::query_as("SELECT selector,verifier,expires_at FROM nuages_api_token")
            .fetch_one(db)
            .await?;
    assert!(hex::encode(selector) == handle && expiry == issued.expires_at());
    let secret = issued.into_secret();
    assert!(!secret.contains(&hex::encode(verifier)));
    let check = |value: String| {
        let mut client = app.client();
        async move {
            client
                .raw(
                    "GET",
                    "/inspect/",
                    &[("authorization", &format!("Bearer {value}"))],
                    &[],
                )
                .await
        }
    };
    let mut altered = secret.clone();
    let last = altered.pop().unwrap();
    altered.push(if last == '0' { '1' } else { '0' });
    check(altered).await?.expect_status(401);
    check(secret.clone()).await?.expect_status(200);

    sqlx::query("CREATE TRIGGER fail_token_audit BEFORE INSERT ON nuages_account_audit
                 WHEN NEW.action IN ('token.issued','token.revoked') BEGIN SELECT RAISE(ABORT,'audit'); END")
        .execute(db).await?;
    assert!(auth.revoke_api_token(&handle).await.is_err());
    assert!(
        auth.issue_api_token(id, &["scan.inspect"], 60)
            .await
            .is_err()
    );
    check(secret.clone()).await?.expect_status(200);
    let live: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM nuages_api_token")
        .fetch_one(db)
        .await?;
    assert_eq!(live, 1);
    sqlx::query("UPDATE nuages_api_token SET expires_at=unixepoch()")
        .execute(db)
        .await?;
    check(secret).await?.expect_status(401);
    app.close().await;
    Ok(())
}
