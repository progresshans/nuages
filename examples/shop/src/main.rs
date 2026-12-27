use nuages::prelude::*;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [command, username] if matches!(command.as_str(), "seed" | "seed-approver") => {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(seed(username, command == "seed-approver"))
        }
        [command, ..] if matches!(command.as_str(), "seed" | "seed-approver") => Err(
            Error::Invalid("usage: seed|seed-approver <existing username>"),
        ),
        _ => shop_app::delivery::from_env(shop_app::app())?.run(),
    }
}

async fn seed(username: &str, approver: bool) -> Result<()> {
    let mut app = shop_app::app();
    match std::env::var("DATABASE_URL") {
        Ok(url) => app = app.database_url(&url),
        Err(std::env::VarError::NotPresent) => {}
        Err(_) => return Err(Error::Invalid("database URL")),
    }
    let app = app.project(".")?.start().await?;
    let data = if approver {
        shop_app::approval::seed_approver(&app, username)
            .await
            .map(|id| serde_json::json!({"organization_id":id}))
    } else {
        shop_app::catalog::seed(&app, username)
            .await
            .and_then(|seed| serde_json::to_value(seed).map_err(Into::into))
    };
    app.close().await;
    println!("{}", serde_json::to_string_pretty(&data?)?);
    Ok(())
}
