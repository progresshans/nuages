use nuages::prelude::*;

/// Local setup returns the business result. The CLI handles JSON, command
/// help, application context and shutdown.
pub(super) fn register(app: App) -> App {
    app.management_json(
        "seed",
        &["username"],
        "Add a buyer and initialize the demo catalog",
        async |app, args| crate::catalog::seed(app, args[0]).await,
    )
    .management_json(
        "preview-price",
        &["username", "organization", "product", "factor"],
        "Preview a price adjustment without rounding or changing the catalog",
        async |app, args| {
            let user = app
                .auth()?
                .find_user(args[0])
                .await?
                .key_for::<User>()
                .ok_or(Error::Forbidden)?;
            let mut items = crate::catalog::preview_prices(
                app.snapshot_for(user).await?,
                args[1].parse()?,
                &[args[2].parse()?],
                args[3].parse()?,
            )
            .await?;
            items.pop().flatten().ok_or(Error::NotFound)
        },
    )
    .management_json(
        "seed-approver",
        &["username"],
        "Add an approver to the demo organization",
        async |app, args| {
            let org = crate::approval::seed_approver(app, args[0]).await?;
            Ok(serde_json::json!({"organization_id":org}))
        },
    )
    .management_json(
        "seed-carrier",
        &["username"],
        "Add an authorized delivery operator",
        async |app, args| crate::delivery::seed_carrier(app, args[0]).await,
    )
}
