//! Staff manage the workshop directory. Visitors see a fixed public
//! projection. Authenticated invitees use separate, owner-only bookings.
use super::{editor, editor_scope};
use nuages::prelude::*;

mod bookings;
pub use bookings::issue_invite;

#[derive(Model)]
#[model(name = "agenda.Speaker", table = "agenda_speaker", audit = Required)]
#[schema(fields(id, name, profile, listed, version))]
struct Speaker {
    id: Key<Self>,
    #[column(label = "발표자 이름", max_len = 80)]
    name: String,
    #[column(label = "담당자용 비공개 프로필", multiline)]
    profile: Option<String>,
    #[column(label = "이름 공개 동의", default = false)]
    listed: bool,
    version: Revision,
}

impl Policy for Speaker {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(editor) {
            Filter::all()
        } else {
            Self::LISTED.eq(true)
        }
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(editor) {
            fields.hide(Self::PROFILE);
        }
        fields
    }
    fn can_create(actor: &Actor) -> bool {
        editor(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        editor(actor) && action == Action::Edit
    }
}

#[derive(Model)]
#[model(name = "agenda.Workshop", table = "agenda_workshop", audit = Required)]
#[schema(fields(id, title, day, speaker, version))]
struct Workshop {
    id: Key<Self>,
    #[column(label = "워크숍 이름", max_len = 120)]
    title: String,
    #[column(label = "진행일")]
    day: Date,
    #[column(label = "발표자 ID", on_delete = Restrict)]
    speaker: Ref<Speaker>,
    version: Revision,
}

impl Policy for Workshop {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(actor: &Actor) -> bool {
        editor(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        editor(actor) && action == Action::Edit
    }
}

schema!(PublicName for Speaker, fields(name), read_only);
schema!(Directory for Workshop, fields(id, title, day, speaker), read_only);

pub(super) fn register(app: App) -> App {
    let speakers = Resource::<Speaker>::new()
        .name("agenda.speakers")
        .narrow(editor_scope)
        .api("/api/staff/speakers/");
    let workshops = Resource::<Workshop>::new()
        .name("agenda.workshops")
        .narrow(editor_scope)
        .api("/api/staff/workshops/");

    // The listing also applies to staff browsing the public directory.
    // Computation receives only the already filtered wire representation.
    let directory = Resource::<Workshop>::new()
        .name("agenda.directory")
        .read_as::<Directory>()
        .nested(
            Workshop::SPEAKER,
            Resource::<Speaker>::new()
                .read_as::<PublicName>()
                .narrow(|_| Speaker::LISTED.eq(true)),
        )
        .with_schema(
            Schema::new()
                .field(Workshop::SPEAKER, FieldOptions::new().label("발표자"))
                .computed_text("summary", "일정 요약", &["title", "speaker"], |row| {
                    Some(format!(
                        "{} · {}",
                        row["title"].as_str()?,
                        row["speaker"]["name"].as_str()?
                    ))
                }),
        )
        .order_by(Workshop::DAY.asc())
        .api("/api/workshops/");

    #[cfg(feature = "html")]
    let (app, speakers, workshops, directory) = (
        app.template("workshop.html", include_str!("workshops/workshop.html")),
        speakers.pages("/staff/speakers/"),
        workshops.pages("/staff/workshops/"),
        directory
            .pages("/workshops/")
            .detail_template("workshop.html"),
    );
    bookings::register(app.mount(speakers).mount(workshops).mount(directory)).management(
        "invite",
        &["workshop", "username"],
        "Issue a workshop invitation to an existing user",
        async |app, args| {
            // Single delivery to the trusted operator. Never accept the code as
            // a command argument or pass it to the server's diagnostic logs.
            let code = issue_invite(app, args[0], args[1]).await?;
            println!("{code}");
            Ok(())
        },
    )
}
