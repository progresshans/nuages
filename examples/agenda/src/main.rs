use nuages::{Error, Result};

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
    application()?.run()
}
