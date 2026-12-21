use nuages::{Error, Result};

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [command, workshop, username] if command == "invite" => {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(invite(workshop, username))
        }
        [command, ..] if command == "invite" => Err(Error::Invalid(
            "usage: invite <workshop ID> <existing username>",
        )),
        _ => agenda::app().run(),
    }
}

async fn invite(workshop: &str, username: &str) -> Result<()> {
    let mut definition = agenda::app();
    match std::env::var("DATABASE_URL") {
        Ok(url) => definition = definition.database_url(&url),
        Err(std::env::VarError::NotPresent) => {}
        Err(_) => return Err(Error::Invalid("database URL")),
    }
    let app = definition.project(".")?.start().await?;
    let code = agenda::issue_invite(&app, workshop, username).await;
    app.close().await;
    // Single delivery to the trusted operator. Never put the code in a URL,
    // command-line argument, diagnostic or server log.
    println!("{}", code?);
    Ok(())
}
