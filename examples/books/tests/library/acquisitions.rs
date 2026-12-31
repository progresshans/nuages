use super::*;

// Upgrade the same library used by the ordinary fresh-install scenario.
// Its first book already has an editor, publisher and lending history.
pub(super) async fn exercise(root: &Path, database: Option<&str>) -> Result<()> {
    const PATH: &str = "/api/staff/acquisitions/";
    let install = project(books_app::with_acquisitions(), root, database)?;
    // Shipment is this library's first UUID owner. Its required audit
    // mapping is framework storage, outside the library's model delta.
    let files = install.migrations();
    files
        .make_app(&AppMigration::new("nuages", "shipment_identity"))?
        .unwrap();
    files
        .make_app(
            &AppMigration::new("library", "acquisitions").depends_on("nuages", "shipment_identity"),
        )?
        .unwrap();
    let source = "library.acquisitions".parse::<MigrationId>()?;
    // The library head includes account/UUID dependencies. Only the
    // independent Board app is absent from this logical source.
    let rollout = files.rollout_from(source.clone())?;
    assert_eq!(rollout.steps.len(), 1);
    assert_eq!(
        rollout.steps[0].app_migration.as_ref().unwrap().to_string(),
        "board.articles"
    );
    let board = "board.articles".parse::<MigrationId>()?;
    assert!(files.rollout_from([source, board])?.steps.is_empty());
    let plan = install
        .migration_app("plan", "library", "acquisitions")
        .await?;
    assert!(plan.contains("nuages.shipment_identity") && plan.contains("library.acquisitions"));
    install
        .migration_app("apply", "library", "acquisitions")
        .await?;
    let app = install.start().await?;
    let clerk = app.test_user("purchaser").await?;
    app.auth()?
        .provision_staff(clerk.id(), "acquisitions", "library.manage")
        .await?;
    let mut staff = clerk.login().await?;
    let data = json!({
        "book_id": "1",
        "purchased_on":"2024-02-29",
        "delivery_slot":"16:10:00.123456",
        "price":"42.10",
        "paid":false
    });
    let item = staff
        .post_json(PATH, data.clone())
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(item["book"]["id"], "1");
    assert_eq!(item["price"], "42.10");
    assert_eq!(item["delivery_slot"], "16:10:00.123456");
    assert_eq!(item["purchased_on"], "2024-02-29");
    assert!(item["received_at"].is_null());
    let key = item["id"].as_str().unwrap();
    let detail = format!("{PATH}{key}/");
    let updated = staff
        .patch_json(
            &detail,
            json!({"version":1,"paid":true,"received_at":"2024-03-01T01:01:00.000001+09:00"}),
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(updated["received_at"], "2024-02-29T16:01:00.000001Z");
    assert_eq!(updated["paid"], true);
    let mut newer = data.clone();
    newer["purchased_on"] = json!("2024-03-01");
    let latest = staff
        .post_json(PATH, newer)
        .await?
        .expect_status(201)
        .json()?;
    let ledger = staff.get(PATH).await?.expect_status(200).json()?;
    assert_eq!(ledger["items"][0]["id"], latest["id"]);
    assert_eq!(ledger["items"][1]["id"], updated["id"]);
    let manifest = json!({"copies":2,"codes":["BK-01","BK-02"],"comment":null});
    let shipment = staff
        .post_json(
            "/api/staff/shipments/",
            json!({"purchase_id":key,"manifest":manifest}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let id = shipment["id"].as_str().unwrap().parse::<UuidKey<()>>()?;
    assert_eq!(shipment["purchase"]["price"], "42.10");
    assert_eq!(shipment["manifest"], manifest);
    let tracking = format!("/api/staff/shipments/{id}/");
    assert_eq!(
        staff.get(&tracking).await?.expect_status(200).json()?,
        shipment
    );
    let mut member = app.test_user("shelfreader").await?.login().await?;
    member.get(&tracking).await?.expect_status(404);
    member.post_json(PATH, data).await?.expect_status(403);
    member.get(&detail).await?.expect_status(404);
    #[cfg(feature = "html")]
    staff.get("/admin/acquisitions/").await?.expect_status(200);
    app.close().await;
    install.migration_command("apply").await?;
    let app = install.start().await?;
    assert_eq!(
        app.audit("library.acquisitions", key.parse().unwrap())
            .await?
            .len(),
        2
    );
    app.close().await;
    Ok(())
}
