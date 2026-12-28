#[path = "../../examples/preferences/app.rs"]
mod preferences;
use super::{Result, json, login, project};
use nuages::prelude::*;
use std::path::Path;

const PATH: &str = "/api/reading-preferences/";

pub(super) async fn exercise(root: &Path, db: Option<&str>, password: &str) -> Result<()> {
    let next = project(preferences::app(), root, db)?;
    let change = next.migrations().preview()?.unwrap();
    assert!(matches!(&change.changes[..],
        [MigrationChange::AddModule { name }] if name == "session_values"
    ));
    next.migrations().make()?;
    next.migration_command("apply").await?;
    assert!(next.migrations().make()?.is_none());
    let app = next.start().await?;
    app.client().get(PATH).await?.expect_status(401);
    let mut first = app.client();
    let login_response = first
        .post_json(
            "/api/auth/login/",
            json!({
                "username":"reader","password":password
            }),
        )
        .await?
        .expect_status(200);
    let cookie = login_response
        .header("set-cookie")
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let mut second = login(&app, "reader", password).await?;
    let original = second.get(PATH).await?.expect_status(200).json()?;
    assert_eq!(original, json!({"public_only":false,"books":"/api/books/"}));
    first
        .post_json(PATH, json!({"public_only":"true"}))
        .await?
        .expect_status(422);
    first
        .post_json(PATH, json!({"public_only":false}))
        .await?
        .expect_status(200);
    let filtered = first
        .post_json(PATH, json!({"public_only":true}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        filtered,
        json!({"public_only":true,"books":"/api/books/?is_public=true"})
    );
    // Both requests use the same browser and the same DB key. A pair
    // of separate get/set operations could lose one of these changes.
    let mut tab = first.clone();
    let toggle = "/api/reading-preferences/toggle/";
    let (a, b) = tokio::join!(
        first.post_json(toggle, json!({})),
        tab.post_json(toggle, json!({}))
    );
    let a = a?.expect_status(200).json()?;
    let b = b?.expect_status(200).json()?;
    assert!((a == filtered && b == original) || (b == filtered && a == original));
    assert_eq!(first.get(PATH).await?.expect_status(200).json()?, filtered);
    let page = first
        .get(filtered["books"].as_str().unwrap())
        .await?
        .expect_status(200)
        .json()?;
    let titles = page["items"].as_array().unwrap();
    assert!(!titles.is_empty());
    assert!(
        titles
            .iter()
            .all(|entry| entry["is_public"] == true && entry.get("staff_note").is_none())
    );
    assert_eq!(second.get(PATH).await?.expect_status(200).json()?, original);
    second
        .post_json(PATH, json!({"public_only":true}))
        .await?
        .expect_status(200);
    second.delete(PATH).await?.expect_status(204);
    assert_eq!(second.get(PATH).await?.expect_status(200).json()?, original);
    assert_eq!(first.get(PATH).await?.expect_status(200).json()?, filtered);
    app.close().await;
    // The same real HTTP cookie works across process-local router instances.
    next.migration_command("apply").await?;
    let reopened = next.start().await?;
    let mut resumed = reopened.client();
    assert_eq!(
        resumed
            .raw("GET", PATH, &[("cookie", cookie)], &[])
            .await?
            .expect_status(200)
            .json()?,
        filtered
    );
    let auth = reopened.auth()?;
    auth.revoke_all(auth.find_user("reader").await?.id).await?;
    resumed
        .raw("GET", PATH, &[("cookie", cookie)], &[])
        .await?
        .expect_status(401);
    let mut fresh = login(&reopened, "reader", password).await?;
    assert_eq!(fresh.get(PATH).await?.expect_status(200).json()?, original);
    reopened.close().await;
    Ok(())
}
