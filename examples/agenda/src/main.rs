use nuages::{Error, Result, data::CursorKey};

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
    let mut app = application()?;
    #[cfg(feature = "signup-profile")]
    {
        app = app.accounts(agenda::accounts_with_profile());
    }
    if let Some(value) = std::env::var_os("AGENDA_CURSOR_KEY") {
        let mut bytes = [0; 32];
        hex::decode_to_slice(value.as_encoded_bytes(), &mut bytes)
            .map_err(|_| Error::Invalid("AGENDA_CURSOR_KEY requires 64 hexadecimal digits"))?;
        app = app.route(agenda::talk_directory(CursorKey::new(bytes)));
    }
    app.run()
}
