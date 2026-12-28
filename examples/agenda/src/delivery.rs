//! Staff send a copy of their own confirmation to their verified address.
//! The holder's name and reservation preferences are never recipient data.
use super::{Event, Reservation, configure, editor, event_resource, reservations};
use nuages::{
    mail::{Attachment as MailAttachment, DeliveryError, Mail, Mailer},
    prelude::*,
    tasks::{Outcome, Retry, Task, TaskContext, TaskKey},
};
use std::time::Duration;

const CONFIRMATION: TaskKey = TaskKey::new("agenda.confirmation", 1);
const INSTRUCTIONS: &str = "instructions";
const KIB: usize = 1024;

/// The optional delivery example adds document slots and a persistent
/// confirmation task to the ordinary Agenda application. Keep a clone of a
/// local mailer to inspect its inbox, or supply a configured transport.
pub fn app_with_mailer(mailer: Mailer) -> App {
    let events = event_resource()
        .attachment(
            Attachment::new("poster", 1, 512 * KIB, |event: &Event, actor| {
                event.approved == Some(true) || actor.is_some_and(editor)
            })
            .label("공개 포스터"),
        )
        .attachment(
            Attachment::new("applications", 4, 256 * KIB, |_, actor| {
                actor.is_some_and(editor)
            })
            .label("신청서 · 편집자 전용"),
        );
    let bookings = reservations::resource()
        .attachment(
            Attachment::new(INSTRUCTIONS, 3, 64 * KIB, |_, actor| {
                actor.is_some_and(editor)
            })
            .label("수령 안내 · 확정 메일에 첨부할 UTF-8 텍스트")
            .validate_reader(instruction),
        )
        .attachment(
            Attachment::new("records", 2, 256 * KIB, |_, actor| {
                actor.is_some_and(editor)
            })
            .label("내부 기록 · 메일에서 제외"),
        )
        .enqueue(reservations::CONFIRM, CONFIRMATION);
    let retry = Retry::new(4, Duration::from_secs(10), Duration::from_secs(30));
    let task = Task::external(CONFIRMATION, retry, move |ctx| {
        let mailer = mailer.clone();
        async move { send_confirmation(ctx, &mailer).await }
    });
    // The small email instructions can stay in memory while larger
    // posters and internal records spill to private temporary files.
    let app = App::new("Agenda")
        .file_storage(FileStorage::local().memory_threshold_bytes(64 * KIB))
        .task(task);
    configure(app, events, bookings)
}

// Only send short plain-text pickup instructions. A filename or declared
// browser MIME type alone does not establish that this is text.
fn instruction(name: &str, input: &mut dyn std::io::BufRead) -> Result<()> {
    if !name.to_ascii_lowercase().ends_with(".txt") {
        return Err(Error::UnsupportedMedia);
    }
    let mut text = String::new();
    let mut nonempty = false;
    loop {
        text.clear();
        match input.read_line(&mut text) {
            Ok(0) => break,
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                return Err(Error::UnsupportedMedia);
            }
            Err(e) => return Err(e.into()),
        }
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(Error::UnsupportedMedia);
        }
        nonempty |= !text.trim().is_empty();
    }
    if !nonempty {
        return Err(Error::UnsupportedMedia);
    }
    Ok(())
}

async fn message(ctx: &TaskContext) -> Result<Mail> {
    // The file reader checks the exact event revision, scope and slot before
    // and after storage I/O. Recheck the recipient after that work, as close
    // as possible to submission. No connection is held over mail transport.
    let files = ctx.attachments(INSTRUCTIONS).await?;
    let (actor, booking, email) = ctx.verified_resource::<Reservation>().await?;
    if !editor(&actor) || !booking.confirmed {
        return Err(Error::Forbidden);
    }
    let address = email.ok_or(Error::Forbidden)?;
    let single_line = |value: &str| {
        value.replace(
            |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'),
            " ",
        )
    };
    let seat = single_line(&booking.seat);
    // The existing task contains a booking key and revision, not a copy
    // of the location. Confirmations queued before the upgrade lack a desk.
    let desk = booking
        .pickup_desk
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("수령 창구 {}\n", single_line(value)))
        .unwrap_or_default();
    let text = format!(
        "직원 계정으로 좌석 예약을 확정했습니다.\n\n공연 {} · 좌석 {seat}\n티켓 수령 {} {} (현지 시각)\n{desk}예약 번호 {}\n",
        booking.performance.id(),
        booking.pickup_day,
        booking.pickup_at,
        booking.id,
    );
    let mut mail = Mail::new(address, "Agenda 예약 확정 안내", text)?.delivery_id(ctx.id())?;
    for file in files {
        instruction(&file.name, &mut file.bytes.as_slice())?;
        mail = mail.attach(MailAttachment::new(file.name, "text/plain", file.bytes)?);
    }
    Ok(mail)
}

async fn send_confirmation(ctx: TaskContext, mailer: &Mailer) -> Outcome {
    let mail = match message(&ctx).await {
        Ok(mail) => mail,
        Err(Error::Unavailable | Error::Timeout | Error::Storage | Error::Io(_)) => {
            return Outcome::Retry;
        }
        Err(_) => return Outcome::Stop,
    };
    match mailer.send(mail).await {
        Ok(()) => Outcome::Done,
        Err(DeliveryError::Temporary) => Outcome::Retry,
        Err(DeliveryError::Permanent) => Outcome::Stop,
        Err(DeliveryError::Unknown) => Outcome::Unknown,
    }
}
