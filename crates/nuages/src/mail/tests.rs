use super::*;

const ADDRESS: &str = "Reader+news@example.test";

#[tokio::test]
async fn local_inboxes_are_private_ordered_and_shared_only_by_clones() -> Result<()> {
    let sender = Mailer::local();
    let inbox = sender.clone();
    let file = Attachment::new("초대장.pdf", "application/pdf", [0, 1, 255])?;
    let mail = Mail::new(ADDRESS, "예약", "Confirmed")?
        .delivery_id("event.42")?
        .html("<p>Confirmed</p>")
        .attach(file);
    assert_eq!(sender.send(mail).await, Ok(()));
    assert_eq!(
        sender.send(Mail::new(ADDRESS, "Update", "Moved")?).await,
        Ok(())
    );
    assert!(Mailer::local().take().is_none());
    assert_eq!(inbox.snapshot().accepted, 2);
    assert_eq!(Mailer::local().snapshot().activity.attempts, 0);
    let first = inbox.take().unwrap();
    assert_eq!(first.to(), ADDRESS);
    assert_eq!(first.id(), Some("event.42"));
    assert_eq!(first.subject(), "예약");
    assert_eq!(first.text(), "Confirmed");
    assert_eq!(first.html_body(), Some("<p>Confirmed</p>"));
    let file = &first.attachments()[0];
    assert_eq!(file.filename(), "초대장.pdf");
    assert_eq!(file.content_type(), "application/pdf");
    assert_eq!(file.bytes(), [0, 1, 255]);
    assert_eq!(sender.take().unwrap().subject(), "Update");
    assert!(inbox.take().is_none());
    Ok(())
}

#[test]
fn headers_are_checked_before_any_provider_receives_them() -> Result<()> {
    for to in [
        "Name <a@b.test>",
        "a@b.test,c@d.test",
        "a@b.test\r\nBcc: c@d.test",
        "a..b@c.test",
    ] {
        assert!(Mail::new(to, "Test", "Body").is_err());
    }
    for subject in ["", " ", "A\0B", "A\nBcc: guest", "A\rB", "A\u{2028}B"] {
        assert!(Mail::new(ADDRESS, subject, "Body").is_err());
    }
    for id in [
        "",
        "bad@id",
        ".bad",
        "bad..id",
        "bad\nheader",
        &"a".repeat(65),
    ] {
        assert!(Mail::new(ADDRESS, "Test", "Body")?.delivery_id(id).is_err());
    }
    for filename in ["", " .. ", "a/b", "c:\\data", "a\r\nb", "a\"b"] {
        assert!(Attachment::new(filename, "text/plain", []).is_err());
    }
    for kind in [
        "",
        "text",
        "text/*",
        "text/plain; a=b",
        "multipart/mixed",
        "text/plain\n",
    ] {
        assert!(Attachment::new("file.txt", kind, []).is_err());
    }
    assert!(Mailer::local().timeout(Duration::ZERO).is_err());
    Ok(())
}

#[tokio::test]
async fn a_custom_timeout_is_ambiguous_and_never_retried() -> Result<()> {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = calls.clone();
    let provider = Mailer::provider(move |_| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::future::pending()
    })
    .timeout(Duration::from_millis(10))?;
    let result = provider.send(Mail::new(ADDRESS, "Test", "Body")?).await;
    assert_eq!(result, Err(DeliveryError::Unknown));
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(provider.take().is_none());
    let sample = provider.snapshot();
    assert_eq!(
        (
            sample.activity.attempts,
            sample.activity.pending,
            sample.activity.failures
        ),
        (1, 0, 1)
    );
    assert_eq!(
        (sample.unknown, sample.timeouts, sample.accepted),
        (1, 1, 0)
    );
    assert!(sample.activity.wait_us > 0);
    Ok(())
}

#[cfg(feature = "sqlite")]
pub(super) mod accounts;
