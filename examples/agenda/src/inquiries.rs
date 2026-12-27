//! Visitors submit a question with an optional contact. Only the staff inbox
//! projects these fields. A receipt is never a capability to read a question.
use super::editor;
use nuages::{dto, prelude::*};
use schemars::JsonSchema;
use serde::Serialize;
use std::time::Duration;

#[derive(Model)]
#[model(name = "agenda.Inquiry", table = "agenda_inquiry")]
#[schema(fields(
    id,
    subject(create_only),
    message(create_only),
    contact(create_only),
    received_at(read_only)
))]
struct Inquiry {
    id: Key<Self>,
    #[column(private, unique, max_len = 64)]
    submission: String,
    #[column(label = "제목", max_len = 120)]
    subject: String,
    #[column(label = "문의 내용", multiline, max_len = 2000)]
    message: String,
    #[column(label = "답변받을 연락처", max_len = 160)]
    contact: Option<String>,
    received_at: UtcDateTime,
}

#[derive(Serialize, JsonSchema)]
struct Receipt {
    received: bool,
}

#[derive(Serialize, JsonSchema)]
struct Message {
    id: Key<Inquiry>,
    subject: String,
    message: String,
    contact: Option<String>,
    received_at: UtcDateTime,
}

#[derive(Serialize, JsonSchema)]
struct Inbox {
    items: Vec<Message>,
    page: u32,
    has_next: bool,
}

pub(super) fn register(app: App) -> App {
    let form = Form::new()
        .field(Input::for_create(Inquiry::SUBJECT).trim().non_blank())
        .field(Input::for_create(Inquiry::MESSAGE).trim().non_blank())
        .field(
            Input::for_create(Inquiry::CONTACT)
                .trim()
                .help("답변이 필요할 때만 연락처를 적으세요."),
        );
    // Allow for percent-encoded UTF-8 on the HTML form as well as JSON.
    let submit = FormView::new("inquiry", form, dto::response::<Receipt>, receive)
        .guest()
        .body_limit(32 * 1024)
        .rate_limit(5, Duration::from_secs(60))
        .api("/api/inquiries/");
    #[cfg(feature = "html")]
    let (app, submit) = (
        app.template_in("agenda", "received.html", include_str!("received.html"))
            .template_in("agenda", "inbox.html", include_str!("inbox.html"))
            .route(
                Route::page(
                    "inquiry.received",
                    "/inquiries/received/",
                    |ctx| async move {
                        ctx.template("agenda/received.html", ctx.url_for("page_inquiry", &[])?)
                    },
                )
                .public(),
            )
            .route(Route::page("inquiry.inbox", "/staff/inquiries/", inbox_html).paged()),
        submit.page("/inquiries/", "운영진에게 문의"),
    );
    app.commands().model::<Inquiry>().form(submit).route(
        Route::get(
            "inquiry.staff",
            "/api/staff/inquiries/",
            dto::response::<Inbox>,
            inbox_json,
        )
        .paged(),
    )
}

async fn receive(ctx: Context, values: Values) -> Result<Response> {
    let contact = values
        .get("contact")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    // The retry identity covers the validated inputs, not the server's time.
    ctx.insert_once(
        Inquiry::SUBMISSION,
        vec![
            Inquiry::SUBJECT.set(values.text("subject")?.to_owned()),
            Inquiry::MESSAGE.set(values.text("message")?.to_owned()),
            Inquiry::CONTACT.set(contact),
            Inquiry::RECEIVED_AT.set(UtcDateTime::now()?),
        ],
    )
    .await?;
    #[cfg(feature = "html")]
    if ctx.is_form() {
        return Response::redirect(&ctx.url_for("inquiry.received", &[])?);
    }
    ctx.json(Receipt { received: true })
}

async fn inbox(ctx: &Context) -> Result<Page<Message>> {
    let mut cmd = ctx.snapshot().await?;
    if !editor(cmd.actor()) {
        return Err(Error::Forbidden);
    }
    let f = Inquiry::cols();
    let rows = Inquiry::query()
        .order_by(f.id.desc())
        .project((f.id, f.subject, f.message, f.contact, f.received_at))
        .page(&mut cmd, ctx.page()?, 20)
        .await?;
    cmd.commit().await?;
    Ok(
        rows.map(|(id, subject, message, contact, received_at)| Message {
            id,
            subject,
            message,
            contact,
            received_at,
        }),
    )
}

async fn inbox_json(ctx: Context) -> Result<Response> {
    let Page {
        items,
        page,
        has_next,
    } = inbox(&ctx).await?;
    ctx.json(Inbox {
        items,
        page,
        has_next,
    })
}

#[cfg(feature = "html")]
async fn inbox_html(ctx: Context) -> Result<Response> {
    let rows = inbox(&ctx).await?;
    let links = ctx.page_links(&rows, "inquiry.inbox", &[], &[])?;
    ctx.template(
        "agenda/inbox.html",
        serde_json::json!({
            "items": rows.items, "number": rows.page, "prev": links.prev, "next": links.next,
        }),
    )
}
