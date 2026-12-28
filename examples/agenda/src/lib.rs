//! Event editing and a public schedule. Only the editor sees internal notes.
use nuages::ChildWrites;
use nuages::prelude::*;
#[cfg(feature = "delivery")]
mod delivery;
#[cfg(feature = "delivery")]
pub use delivery::app_with_mailer;
mod inquiries;
mod performances;
mod presentations;
mod profile;
mod reservations;
mod talks;
mod workshops;
pub use performances::Performance;
pub use presentations::Presentation;
pub use profile::accounts_with_profile;
pub use reservations::{Reservation, Ticket};
pub use talks::talk_directory;
pub use workshops::issue_invite;

#[derive(Model)]
#[model(name = "agenda.Event", table = "agenda_event", audit = Required)]
#[schema(fields(id, title, track, room, seats, note, approved, version))]
pub struct Event {
    pub id: Key<Self>,
    #[column(label = "행사명", max_len = 120)]
    pub title: String,
    #[column(label = "분야 코드 (영문, 숫자, -, _)", max_len = 48)]
    pub track: String,
    #[column(label = "장소", max_len = 100)]
    pub room: String,
    #[column(label = "좌석 수", min = 0)]
    pub seats: Option<i64>,
    #[column(label = "내부 메모", multiline)]
    pub note: Option<String>,
    #[column(label = "승인 여부")]
    pub approved: Option<bool>,
    pub version: Revision,
}

fn editor(actor: &Actor) -> bool {
    actor.is_staff() && actor.can("agenda.manage")
}

fn schedule_staff(actor: &Actor) -> bool {
    actor.is_staff() && (actor.can("agenda.manage") || actor.can("agenda.view"))
}

/// Provision a fresh viewer without changing any existing group's grants.
/// This is a trusted local operator command, never a request parameter.
pub async fn grant_viewer(app: &Application, username: &str) -> Result<()> {
    let auth = app.auth()?;
    let user = auth.find_user(username).await?;
    if user.is_staff() || user.can("agenda.manage") || user.can("agenda.view") {
        return Err(Error::Invalid("viewer requires a new non-staff account"));
    }
    let group = format!("agenda-view-{}", UuidKey::<()>::new_v4()?);
    auth.provision_staff(user.id, &group, "agenda.view").await
}

fn editor_scope<M>(actor: Option<&Actor>) -> Filter<M> {
    if actor.is_some_and(editor) {
        Filter::all()
    } else {
        Filter::none()
    }
}

fn published(_: Option<&Actor>) -> Filter<Event> {
    Event::APPROVED.eq(Some(true))
}

impl Policy for Event {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(schedule_staff) {
            Filter::all()
        } else {
            published(actor)
        }
    }

    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(editor) {
            fields.hide(Self::NOTE);
        }
        if !actor.is_some_and(schedule_staff) {
            fields.hide(Self::APPROVED);
        }
        fields
    }

    fn can_create(actor: &Actor) -> bool {
        editor(actor)
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        editor(actor) && matches!(action, Action::Edit | Action::Delete)
    }

    fn can_admin(actor: &Actor) -> bool {
        schedule_staff(actor)
    }

    fn can_manage(actor: &Actor) -> bool {
        editor(actor)
    }

    fn can_view_history(&self, actor: &Actor) -> bool {
        schedule_staff(actor)
    }
}

// The same reviewed fields define the read-only route and the typed
// response. Optional seat counts remain decimal strings or JSON null.
projection! {
    #[projection(read, dto)]
    Program for Event { id, title, room, seats }
}

pub fn app() -> App {
    configure(
        App::new("Agenda"),
        Resource::new(),
        reservations::resource(),
    )
}

fn configure(app: App, events: Resource<Event>, bookings: Resource<Reservation>) -> App {
    #[cfg(feature = "translations")]
    let app = app.locale(presentations::english());
    let events = events
        .name("agenda.events")
        .api("/api/events/")
        .search(Event::TITLE)
        .children(
            "talks",
            Presentation::EVENT,
            presentations::resource(),
            ChildWrites::new().create().update().delete().extra(2),
        );
    #[cfg(feature = "html")]
    let events = events
        .pages("/events/")
        .admin(
            Admin::at("/admin/events/")
                .label("행사 관리")
                .column(Event::TITLE)
                .column(Event::ROOM)
                .column(Event::TRACK)
                .column(Event::SEATS)
                .column(Event::APPROVED)
                .search(Event::TITLE)
                .search(Event::ROOM)
                .filter_by(Event::TRACK)
                .filter_by(Event::SEATS)
                .filter_by(Event::APPROVED)
                .sortable(Event::TITLE)
                .sortable(Event::ROOM)
                .sortable(Event::SEATS)
                .history()
                .list_edit(Event::TITLE),
        )
        .admin_page_for("inquiries", "문의함", editor, |view| async move {
            Response::redirect(&view.page_url(view.page()?, "inquiry.inbox", &[], &[])?)
        })
        .admin_page("pending", "승인 대기 행사 JSON", |view| async move {
            let pending = view
                .objects()
                .filter(Event::APPROVED.is_null())
                .page(view.page()?)
                .await?;
            Response::json_attachment("pending-events.json", pending)
        });

    // Keep the guest program identical for editors and anonymous visitors.
    let guide = Resource::<Event>::new()
        .name("agenda.program")
        .read_as::<Program>()
        .narrow(published)
        .view(
            Route::list("program_json", "/api/guide/{slug}/", program_json)
                .public()
                .slug("slug")
                .query("q"),
        );
    let app = app.accounts(profile::accounts());
    #[cfg(feature = "html")]
    let app = app
        .admin_site("/admin/")
        .template("guide.html", include_str!("guide.html"))
        .template_in("agenda", "review.html", include_str!("review.html"));
    #[cfg(feature = "html")]
    let guide = guide.view(
        Route::list_page("program", "/guide/{slug}/", program)
            .public()
            .slug("slug")
            .query("q"),
    );
    let app = app
        .module("agenda.schedule", |app| {
            app.mount(events).mount(guide).management(
                "viewer",
                &["username"],
                "Grant schedule viewing to an existing non-staff user",
                async |app, args| grant_viewer(app, args[0]).await,
            )
        })
        .mount(performances::resource())
        .mount(bookings)
        .mount(reservations::tickets());
    app.module("agenda.talks", talks::register)
        .module("agenda.inquiries", inquiries::register)
        .module("agenda.workshops", workshops::register)
        .module("agenda.profile", profile::register)
}

async fn schedule(ctx: &ListView<Event>) -> Result<Page<Program>> {
    let mut rows = ctx
        .objects()
        .narrow(Event::TRACK.eq(ctx.param("slug")?.to_owned()));
    if let Some(term) = ctx.query::<&str>("q")?.filter(|s| !s.is_empty()) {
        rows = rows.filter(Event::TITLE.contains(term));
    }
    rows.page_as::<Program>(ctx.page()?).await
}

async fn program_json(ctx: ListView<Event>) -> Result<Response> {
    ctx.json(schedule(&ctx).await?)
}

#[cfg(feature = "html")]
async fn program(ctx: ListView<Event>) -> Result<Response> {
    let result = schedule(&ctx).await?;
    let slug = ctx.param("slug")?;
    let q = ctx.query::<&str>("q")?.unwrap_or("");
    let path = [("slug", slug)];
    let query = [("q", q)];
    let links = ctx.page_links(&result, "program", &path, &query)?;
    ctx.template(
        "guide.html",
        serde_json::json!({
            "slug":slug,"q":q,"items":result.items,"number":result.page,
            "prev":links.prev,"next":links.next,
            "action":ctx.url_for("program",&path)?,
            "inquiry":ctx.url_for("page_inquiry",&[])?,
            "api":ctx.page_url(result.page, "program_json", &path, &query)?,
        }),
    )
}
