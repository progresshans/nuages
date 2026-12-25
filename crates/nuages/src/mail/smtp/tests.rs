use super::*;
use crate::mail::Attachment;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

const FROM: &str = "sender@example.test";
const TO: &str = "reader@example.test";

fn multipart() -> Result<Mail> {
    Mail::new(TO, "Booking", "Confirmed\n.Thanks")?
        .html("<p>Confirmed</p>")
        .attach(Attachment::new(
            "ticket.pdf",
            "application/pdf",
            [0, 255, 128, 13],
        )?)
        .delivery_id("booking.123")
}

#[test]
fn configuration_never_downgrades_a_remote_endpoint_or_shows_credentials() {
    for config in [
        Smtp::local(2525).credentials("sentinel", "secret"),
        Smtp::relay("relay.example.test").credentials("sentinel", ""),
        Smtp::relay("sentinel:secret@relay.example.test"),
        Smtp::starttls("smtp://sentinel.example.test"),
        Smtp::local(0),
    ] {
        let Err(error) = Mailer::smtp(FROM, config) else {
            panic!("invalid SMTP settings accepted")
        };
        assert!(!format!("{error:?}").contains("sentinel"));
    }
    assert!(
        Mailer::smtp(
            "sender@example.test\r\nBcc: other@example.test",
            Smtp::local(25)
        )
        .is_err()
    );
}

async fn read(stream: &mut BufReader<TcpStream>) -> Result<String> {
    let mut line = String::new();
    if stream.read_line(&mut line).await? == 0 {
        return Err(Error::Unavailable);
    }
    Ok(line)
}

async fn greet(server: &TcpListener) -> Result<BufReader<TcpStream>> {
    let mut stream = BufReader::new(server.accept().await?.0);
    stream
        .get_mut()
        .write_all(b"220 relay.example.test ready\r\n")
        .await?;
    assert!(read(&mut stream).await?.starts_with("EHLO "));
    stream
        .get_mut()
        .write_all(b"250-relay.example.test\r\n250 AUTH PLAIN\r\n")
        .await?;
    Ok(stream)
}

async fn receive(server: &TcpListener, reply: Option<&str>) -> Result<String> {
    let mut stream = greet(server).await?;
    for (command, response) in [
        ("MAIL FROM:<sender@example.test>", "250 Sender OK\r\n"),
        ("RCPT TO:<reader@example.test>", "250 Recipient OK\r\n"),
        ("DATA", "354 Send message\r\n"),
    ] {
        assert!(read(&mut stream).await?.trim_end() == command);
        stream.get_mut().write_all(response.as_bytes()).await?;
    }
    let mut wire = String::new();
    loop {
        let line = read(&mut stream).await?;
        if line == ".\r\n" {
            break;
        }
        wire.push_str(&line);
    }
    if let Some(response) = reply {
        stream.get_mut().write_all(response.as_bytes()).await?;
    }
    // Deliberately drop before QUIT. Only DATA's final response matters.
    Ok(wire)
}

async fn local() -> Result<(TcpListener, Mailer)> {
    let server = TcpListener::bind("127.0.0.1:0").await?;
    let mailer = Mailer::smtp(FROM, Smtp::local(server.local_addr()?.port()))?
        .timeout(Duration::from_secs(5))?;
    Ok((server, mailer))
}

#[tokio::test]
async fn actual_smtp_framing_and_mime_keep_one_recipient_and_exact_bytes() -> Result<()> {
    let (server, mailer) = local().await?;
    let message = multipart()?;
    let (sent, wire) = tokio::join!(
        mailer.send(message),
        receive(&server, Some("250 accepted\r\n"))
    );
    assert_eq!(sent, Ok(()));
    assert!(mailer.take().is_none());
    let wire = wire?;
    for fragment in [
        "From: sender@example.test",
        "To: reader@example.test",
        "Message-ID: <booking.123@example.test>",
        "Subject: Booking",
        "multipart/mixed",
        "multipart/alternative",
        "text/plain",
        "Confirmed\r\n..Thanks",
        "text/html",
        "<p>Confirmed</p>",
        "Content-Type: application/pdf",
        "Content-Disposition: attachment; filename=\"ticket.pdf\"",
        "Content-Transfer-Encoding: base64",
        "AP+ADQ==",
    ] {
        assert!(wire.contains(fragment), "missing MIME fragment {fragment}");
    }
    Ok(())
}

#[tokio::test]
async fn smtp_negative_and_missing_data_replies_have_distinct_outcomes() -> Result<()> {
    for (reply, expected) in [
        (
            Some("451 sentinel@example.test temporarily rejected\r\n"),
            DeliveryError::Temporary,
        ),
        (
            Some("550 sentinel@example.test denied\r\n"),
            DeliveryError::Permanent,
        ),
        (Some("354 unexpected reply\r\n"), DeliveryError::Unknown),
        (None, DeliveryError::Unknown),
    ] {
        let (server, mailer) = local().await?;
        let message = Mail::new(TO, "Subject", "Body")?;
        let (sent, wire) = tokio::join!(mailer.send(message), receive(&server, reply));
        assert!(wire?.contains("Body"));
        assert_eq!(sent, Err(expected));
        assert!(!format!("{sent:?}").contains("sentinel"));
    }
    Ok(())
}

#[tokio::test]
async fn no_plaintext_auth_even_when_server_advertises_it() -> Result<()> {
    for implicit in [false, true] {
        let server = TcpListener::bind("127.0.0.1:0").await?;
        let config = if implicit {
            Smtp::relay("127.0.0.1")
        } else {
            Smtp::starttls("127.0.0.1")
        };
        let mailer = Mailer::smtp(
            FROM,
            config
                .port(server.local_addr()?.port())
                .credentials("sender", "secret"),
        )?
        .timeout(Duration::from_secs(5))?;
        let message = Mail::new(TO, "Title", "Body")?;
        let handle = async {
            if implicit {
                let mut stream = server.accept().await?.0;
                assert_eq!(stream.read_u8().await?, 0x16); // TLS handshake
            } else {
                let mut stream = greet(&server).await?;
                // STARTTLS was not advertised. No AUTH, envelope or DATA.
                let mut next = String::new();
                assert_eq!(stream.read_line(&mut next).await?, 0);
            }
            Ok::<_, Error>(())
        };
        let (sent, observed) = tokio::join!(mailer.send(message), handle);
        observed?;
        assert!(sent.is_err() && sent != Err(DeliveryError::Unknown));
    }
    Ok(())
}

#[tokio::test]
async fn losing_contact_before_any_envelope_is_retryable() -> Result<()> {
    let (server, mailer) = local().await?;
    let mail = Mail::new(TO, "Title", "Body")?;
    let reject = async { server.accept().await.map(drop) };
    let (sent, rejected) = tokio::join!(mailer.send(mail), reject);
    rejected?;
    assert_eq!(sent, Err(DeliveryError::Temporary));
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn account_link_reaches_the_wire_and_can_only_be_redeemed_once() -> Result<()> {
    let (server, mailer) = local().await?;
    let (_root, app) = crate::mail::tests::accounts::site(mailer, 1).await?;
    let auth = app.auth()?;
    let password = crate::UuidKey::<()>::new_v4()?.to_string();
    auth.request_email_signup("Reader", TO, &password, "")
        .await?;
    let wire = tokio::time::timeout(
        Duration::from_secs(5),
        receive(&server, Some("250 accepted\r\n")),
    )
    .await
    .map_err(|_| Error::Timeout)??;
    // Long text lines are quoted-printable on the wire. Redeem what a
    // receiver would actually read, including any folded lines.
    let (headers, body) = wire.split_once("\r\n\r\n").ok_or(Error::Internal)?;
    let decoded = if headers
        .to_ascii_lowercase()
        .contains("content-transfer-encoding: quoted-printable")
    {
        String::from_utf8(
            quoted_printable::decode(body, quoted_printable::ParseMode::Strict)
                .map_err(|_| Error::Internal)?,
        )
        .map_err(|_| Error::Internal)?
    } else {
        body.to_owned()
    };
    let token = decoded
        .lines()
        .find_map(|line| line.strip_prefix("https://accounts.example.test/verify?token="))
        .expect("trusted frontend URL");
    assert_eq!(token.len(), 64);
    assert!(!wire.contains(&password));
    assert!(auth.take_mail().is_none());
    auth.confirm_email(token, &password).await?;
    assert!(auth.confirm_email(token, &password).await.is_err());
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
#[ignore = "needs an isolated capture-only SMTP service on NUAGES_TEST_SMTP_PORT"]
async fn isolated_smtp_accepts_multipart_and_account_mail() -> Result<()> {
    use tokio::sync::mpsc;
    let port = std::env::var("NUAGES_TEST_SMTP_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(Error::Invalid("missing test SMTP port"))?;
    let smtp = Mailer::smtp(FROM, Smtp::local(port))?.timeout(Duration::from_secs(10))?;
    assert_eq!(smtp.send(multipart()?).await, Ok(()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let monitored = Mailer::provider(move |mail| {
        let smtp = smtp.clone();
        let tx = tx.clone();
        async move {
            let result = smtp.send(mail).await;
            let _ = tx.send(result);
            result
        }
    });
    let (_root, app) = crate::mail::tests::accounts::site(monitored, 2).await?;
    let auth = app.auth()?;
    let user = auth
        .create_user("Reader", &crate::UuidKey::<()>::new_v4()?.to_string())
        .await?;
    auth.set_verified_email(user.id, TO).await?;
    app.client()
        .post_json(
            "/api/auth/password/reset/",
            serde_json::json!({"email": TO}),
        )
        .await?
        .expect_status(204);
    app.close().await;
    assert_eq!(rx.try_recv(), Ok(Ok(())));
    assert!(rx.try_recv().is_err());
    Ok(())
}
