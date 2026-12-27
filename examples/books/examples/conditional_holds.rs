//! A separate Books process for installations with conditional indexes.
fn main() -> nuages::Result<()> {
    books_app::with_holds().run()
}

#[cfg(all(test, feature = "sqlite"))]
#[tokio::test]
async fn pickups_use_one_active_slot_and_keep_cancelled_receipts() -> nuages::Result<()> {
    use serde_json::json;
    let root = tempfile::tempdir()?;
    let portable = books_app::app().project(root.path())?;
    assert!(
        !portable
            .constraint_plan()?
            .models
            .contains_key("library.Hold")
    );
    portable.migrations().make()?;
    portable.migration_command("apply").await?;

    let project = books_app::with_holds().project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let verified = project.verified_constraints().await?;
    assert_eq!(
        verified.models["library.Hold"].conditional_unique[0].columns,
        ["book_id"]
    );

    let app = project.start().await?;
    let mut alice = app.test_user("alice").await?.login().await?;
    let mut sam = app.test_user("sam").await?.login().await?;
    let book = alice
        .post_json("/api/books/", json!({"title":"Rust", "is_public":true}))
        .await?
        .expect_status(201)
        .json()?;
    let base = format!("/api/books/{}/holds/", book["id"].as_str().unwrap());
    let (a, b) = tokio::join!(
        alice.post_json(&base, json!({})),
        sam.post_json(&base, json!({}))
    );
    let (a, b) = (a?, b?);
    let (mut owner, mut other, receipt) = match (a.status(), b.status()) {
        (201, 409) => (alice, sam, a.json()?),
        (409, 201) => (sam, alice, b.json()?),
        codes => panic!("expected a single pickup, got {codes:?}"),
    };
    let id = receipt["id"].as_str().unwrap().parse::<i64>().unwrap();
    let cancel = format!("{base}{id}/cancel/");
    other
        .post_json(&cancel, json!({}))
        .await?
        .expect_status(404);
    let released = owner
        .post_json(&cancel, json!({}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(released["active"], false);
    let latest = other
        .post_json(&base, json!({}))
        .await?
        .expect_status(201)
        .json()?;
    assert_ne!(receipt["id"], latest["id"]);
    assert_eq!(
        owner
            .post_json(&cancel, json!({}))
            .await?
            .expect_status(200)
            .json()?,
        released
    );
    owner.post_json(&base, json!({})).await?.expect_status(409);
    assert_eq!(app.audit("library.Hold", id).await?.len(), 2);
    app.close().await;
    Ok(())
}
