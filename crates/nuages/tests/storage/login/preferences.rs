//! Browser-only preferences share the real credential lifetime.
use nuages::prelude::*;
use serde_json::{Value, json};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;

const KEY: SessionKey<Option<bool>> = SessionKey::new("desk.include-closed.v1");
const OTHER_TYPE: SessionKey<i64> = SessionKey::new("desk.include-closed.v1");

fn flag() -> Value {
    json!({"type":"boolean"})
}

fn empty() -> Value {
    json!({"type":"object","properties":{},"additionalProperties":false})
}

#[test]
fn session_keys_require_an_account_and_a_unique_name() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let configured = || App::new("Site").accounts(Accounts::username());
    for invalid in [
        App::new("Site").session_key(KEY),
        configured().session_key(KEY).session_key(OTHER_TYPE),
        configured().session_key(SessionKey::<bool>::new(" ")),
    ] {
        assert!(matches!(invalid.project(dir.path()), Err(Error::Schema(_))));
    }
    Ok(())
}

async fn present(ctx: Context) -> Result<Response> {
    let value = ctx.session_get(KEY).await?;
    ctx.json(value == Some(None))
}

async fn save(ctx: Context) -> Result<Response> {
    ctx.session_set(KEY, &None).await?;
    ctx.json(true)
}

async fn count(db: &mut SqliteConnection) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM nuages_session_value")
            .fetch_one(db)
            .await?,
    )
}

#[tokio::test]
async fn browser_values_follow_logout_expiry_and_revocation_after_admission() -> Result<()> {
    let waiting = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let wake = waiting.clone();
    let barrier = release.clone();
    let app = App::new("Desk")
        .session_key(KEY)
        .accounts(Accounts::username().api_tokens("desk"))
        .route(Route::get("preference", "/value/", flag, present))
        .route(Route::post("save", "/value/", empty, flag, save))
        .route(Route::delete("clear", "/value/", |ctx| async move {
            ctx.session_remove(KEY).await
        }))
        .route(Route::post(
            "take",
            "/take/",
            empty,
            flag,
            |ctx| async move { ctx.json(ctx.session_take(KEY).await? == Some(None)) },
        ))
        .route(Route::post(
            "unchanged",
            "/unchanged/",
            empty,
            flag,
            |ctx| async move {
                let change = ctx.session_update(KEY, |_| Err(Error::Forbidden)).await;
                ctx.json(matches!(change, Err(Error::Forbidden)))
            },
        ))
        .route(Route::get(
            "invalid_take",
            "/take/",
            flag,
            |ctx| async move { ctx.json(ctx.session_take(KEY).await?.is_some()) },
        ))
        .route(Route::get("unsafe_save", "/unsafe/", flag, save))
        .route(Route::get("token", "/token/", flag, present).api_token())
        .route(Route::get(
            "mismatch",
            "/mistyped/",
            flag,
            |ctx| async move { ctx.json(ctx.session_get(OTHER_TYPE).await?.is_some()) },
        ))
        .route(Route::post("paused", "/paused/", empty, flag, move |ctx| {
            let waiting = wake.clone();
            let release = barrier.clone();
            async move {
                waiting.notify_one();
                release.notified().await;
                save(ctx).await
            }
        }))
        .test()
        .await?;
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(app.database_path()))
            .await?;
    let user = app.test_user("reader").await?;
    let mut first = user.login().await?;
    let mut second = user.login().await?;
    first.get("/unsafe/").await?.expect_status(403);
    first
        .raw("HEAD", "/unsafe/", &[], &[])
        .await?
        .expect_status(403);
    first.get("/mistyped/").await?.expect_status(500);
    assert_eq!(count(&mut db).await?, 0);
    first
        .post_json("/value/", json!({}))
        .await?
        .expect_status(200);
    assert_eq!(first.get("/value/").await?.expect_status(200).json()?, true);
    assert_eq!(
        second.get("/value/").await?.expect_status(200).json()?,
        false
    );
    first.get("/take/").await?.expect_status(403);
    assert_eq!(
        first
            .post_json("/unchanged/", json!({}))
            .await?
            .expect_status(200)
            .json()?,
        true
    );
    let mut tab = first.clone();
    let (one, two) = tokio::join!(
        first.post_json("/take/", json!({})),
        tab.post_json("/take/", json!({}))
    );
    let (one, two) = (
        one?.expect_status(200).json()?,
        two?.expect_status(200).json()?,
    );
    assert!(matches!(
        (one.as_bool(), two.as_bool()),
        (Some(true), Some(false)) | (Some(false), Some(true))
    ));
    assert_eq!(count(&mut db).await?, 0);
    first
        .post_json("/value/", json!({}))
        .await?
        .expect_status(200);

    // A service token for this exact account cannot select a browser session.
    let token = app
        .auth()?
        .issue_api_token(user.id(), &["token"], 60)
        .await?
        .into_secret();
    app.client()
        .raw(
            "GET",
            "/token/",
            &[("authorization", &format!("Bearer {token}"))],
            &[],
        )
        .await?
        .expect_status(401);

    // Upgrade recovery must be possible even before decoding the old format.
    sqlx::query("UPDATE nuages_session_value SET value_json='42'")
        .execute(&mut db)
        .await?;
    first
        .post_json("/take/", json!({}))
        .await?
        .expect_status(500);
    assert_eq!(count(&mut db).await?, 1);
    first.get("/value/").await?.expect_status(500);
    first.delete("/value/").await?.expect_status(204);
    assert_eq!(count(&mut db).await?, 0);
    first
        .post_json("/value/", json!({}))
        .await?
        .expect_status(200);
    let csrf = first.csrf().await?;
    first
        .raw(
            "POST",
            "/api/auth/logout/",
            &[("origin", "http://127.0.0.1:8000"), ("x-csrf-token", &csrf)],
            &[],
        )
        .await?
        .expect_status(204);
    assert_eq!(count(&mut db).await?, 0);

    second
        .post_json("/value/", json!({}))
        .await?
        .expect_status(200);
    sqlx::query("UPDATE nuages_session SET idle_until=0")
        .execute(&mut db)
        .await?;
    second.get("/value/").await?.expect_status(401);
    app.client().get("/api/session/").await?.expect_status(200);
    assert_eq!(count(&mut db).await?, 0);

    let mut third = user.login().await?;
    third
        .post_json("/value/", json!({}))
        .await?
        .expect_status(200);
    let save = third.post_json("/paused/", json!({}));
    let revoke = async {
        waiting.notified().await;
        let result = app.auth()?.revoke_all(user.id()).await;
        release.notify_one();
        result
    };
    let (response, revoked) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(save, revoke)
    })
    .await
    .map_err(|_| Error::Timeout)?;
    revoked?;
    response?.expect_status(401);
    assert_eq!(count(&mut db).await?, 0);
    db.close().await?;
    app.close().await
}
