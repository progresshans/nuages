use nuages::prelude::*;

/// Local setup returns the business result. The CLI handles JSON, command
/// help, application context and shutdown for all three actions.
pub(super) fn register(app: App) -> App {
    app.management_json(
        "seed",
        &["username"],
        "Add a buyer and initialize the demo catalog",
        async |app, args| crate::catalog::seed(app, args[0]).await,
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
