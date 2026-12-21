use nuages::prelude::*;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [command, username] if command == "seed" => tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?
            .block_on(seed(username)),
        [command] if command == "seed" => Err(Error::Invalid("usage: seed <existing username>")),
        _ => shop_app::app().run(),
    }
}

async fn seed(username: &str) -> Result<()> {
    let mut app = shop_app::app();
    match std::env::var("DATABASE_URL") {
        Ok(url) => app = app.database_url(&url),
        Err(std::env::VarError::NotPresent) => {}
        Err(_) => return Err(Error::Invalid("database URL")),
    }
    let app = app.project(".")?.start().await?;
    let data = shop_app::catalog::seed(&app, username).await;
    app.close().await;
    println!("{}", serde_json::to_string_pretty(&data?)?);
    Ok(())
}
