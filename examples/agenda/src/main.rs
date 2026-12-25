use nuages::{Error, Result};

enum Local<'a> {
    Invite {
        workshop: &'a str,
        username: &'a str,
    },
    Viewer(&'a str),
}

// Only an explicit example setting selects the capture-only SMTP server.
// Supplying an unsupported or malformed setting must not silently lose mail.
fn application() -> Result<nuages::App> {
    #[cfg(not(feature = "smtp"))]
    if std::env::var_os("AGENDA_LOCAL_SMTP_PORT").is_some() {
        return Err(Error::Invalid(
            "AGENDA_LOCAL_SMTP_PORT requires --features smtp",
        ));
    }
    #[cfg(feature = "smtp")]
    if let Some(port) = std::env::var_os("AGENDA_LOCAL_SMTP_PORT") {
        use nuages::mail::{Mailer, Smtp};
        let port = port
            .to_str()
            .and_then(|value| value.parse().ok())
            .ok_or(Error::Invalid("invalid local SMTP port"))?;
        return Ok(agenda::app_with_mailer(Mailer::smtp(
            "agenda@example.test",
            Smtp::local(port),
        )?));
    }
    #[cfg(feature = "delivery")]
    {
        Ok(agenda::app_with_mailer(nuages::mail::Mailer::local()))
    }
    #[cfg(not(feature = "delivery"))]
    {
        Ok(agenda::app())
    }
}

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let operation = match args.as_slice() {
        [command, workshop, username] if command == "invite" => {
            Local::Invite { workshop, username }
        }
        [command, username] if command == "viewer" => Local::Viewer(username),
        [command, ..] if command == "invite" || command == "viewer" => {
            return Err(Error::Invalid(
                "usage: invite <workshop ID> <existing username> or viewer <existing username>",
            ));
        }
        _ => return application()?.run(),
    };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(local(operation))
}

async fn local(operation: Local<'_>) -> Result<()> {
    let mut definition = application()?;
    match std::env::var("DATABASE_URL") {
        Ok(url) => definition = definition.database_url(&url),
        Err(std::env::VarError::NotPresent) => {}
        Err(_) => return Err(Error::Invalid("database URL")),
    }
    let app = definition.project(".")?.start().await?;
    let result = match operation {
        Local::Viewer(username) => agenda::grant_viewer(&app, username).await,
        Local::Invite { workshop, username } => {
            // Single delivery to the trusted operator. Never put the code in
            // a URL, command-line argument, diagnostic or server log.
            agenda::issue_invite(&app, workshop, username)
                .await
                .map(|code| println!("{code}"))
        }
    };
    app.close().await;
    result
}
