use nuages::prelude::*;

/// Local setup shares the application's command help, configuration, identity
/// checks and shutdown. Only the result goes to the caller's standard output.
pub(super) fn register(app: App) -> App {
    app.management(
        "seed",
        &["username"],
        "Add a buyer and initialize the demo catalog",
        async |app, args| {
            let data = crate::catalog::seed(app, args[0]).await?;
            println!("{}", serde_json::to_string_pretty(&data)?);
            Ok(())
        },
    )
    .management(
        "seed-approver",
        &["username"],
        "Add an approver to the demo organization",
        async |app, args| {
            let org = crate::approval::seed_approver(app, args[0]).await?;
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({"organization_id":org}))?
            );
            Ok(())
        },
    )
    .management(
        "seed-carrier",
        &["username"],
        "Add an authorized delivery operator",
        async |app, args| {
            let data = crate::delivery::seed_carrier(app, args[0]).await?;
            println!("{}", serde_json::to_string_pretty(&data)?);
            Ok(())
        },
    )
}
