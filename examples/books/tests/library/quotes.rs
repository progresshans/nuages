use super::*;
use books_app::quotes::{Stage, copy_prices, require_prices};

const QUOTE: &str = "/api/staff/books/1/quotes/";

async fn operator(app: &Application, name: &str) -> Result<Client> {
    let account = app.test_user(name).await?;
    app.auth()?
        .provision_staff(account.id(), "purchasing", "library.manage")
        .await?;
    account.login().await
}

pub(super) async fn exercise(root: &Path, database: Option<&str>) -> Result<()> {
    let old = project(Stage::Portable.app(), root, database)?;
    let original = old
        .migrations()
        .make_app(&AppMigration::new("library", "quotes"))?
        .unwrap();
    let bytes = fs::read(&original)?;
    old.migration_command("apply").await?;
    let app = old.start().await?;
    let mut old_writer = operator(&app, "buyer1").await?;
    let receipt = old_writer
        .post_json(QUOTE, json!({"price":"179.9901"}))
        .await?
        .expect_status(201)
        .json()?;
    let id = receipt["id"].as_str().unwrap();
    let lookup = format!("/api/staff/quotes/{id}/");
    app.close().await;

    let bridge = project(Stage::Both.app(), root, database)?;
    bridge
        .migrations()
        .make_app(&AppMigration::new("library", "quote_bridge"))?
        .unwrap();
    bridge.migration_command("apply").await?;
    let app = bridge.start().await?;
    let mut writer = operator(&app, "buyer2").await?;
    assert_eq!(
        writer.get(&lookup).await?.expect_status(200).json()?,
        receipt
    );
    let second = writer
        .post_json(QUOTE, json!({"price":"180.0000"}))
        .await?
        .expect_status(201)
        .json()?;
    let next = format!("/api/staff/quotes/{}/", second["id"].as_str().unwrap());
    let mut guest = app.test_user("price_reader").await?.login().await?;
    guest.get(&lookup).await?.expect_status(403);
    app.close().await;
    let plan = bridge.backfill(&copy_prices())?;
    let before = bridge.backfill_progress(&plan).await?;
    assert_eq!((before.pending, before.matched), (1, 1));
    let part = bridge.backfill_resume(&plan, "prices", 1).await?;
    assert_eq!(part.step.filled, 1);
    drop(bridge);

    let resumed = project(Stage::Both.app(), root, database)?;
    let same = resumed.backfill(&copy_prices())?;
    assert_eq!(same, plan);
    let end = resumed.backfill_resume(&same, "prices", 4).await?;
    assert!(end.is_complete());
    assert_eq!(end.step.filled, 0);
    assert!(resumed.backfill_status(&same).await?.is_complete());

    let current = project(Stage::Native.app(), root, database)?;
    current
        .migrations()
        .make_app(&AppMigration::new("library", "native_quotes").upgrade(require_prices()))?
        .unwrap();
    current.migration_command("apply").await?;
    current.migration_command("apply").await?;
    assert!(resumed.backfill_status(&same).await.is_err());
    let app = current.start().await?;
    let mut buyer = operator(&app, "buyer3").await?;
    assert_eq!(
        buyer.get(&lookup).await?.expect_status(200).json()?,
        receipt
    );
    assert_eq!(buyer.get(&next).await?.expect_status(200).json()?, second);
    assert_eq!(
        app.audit("library.Quote", id.parse().unwrap()).await?.len(),
        1
    );
    buyer
        .post_json(QUOTE, json!({"price":"185.1234"}))
        .await?
        .expect_status(201);
    app.close().await;
    assert_eq!(fs::read(original)?, bytes);
    Ok(())
}
