//! Agenda owns badge information. The authentication table and session
//! response do not acquire any of these fields.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "agenda.Profile", table = "agenda_profile")]
#[schema(fields(id, badge_name, introduction, version))]
struct Profile {
    id: Key<Self>,
    #[column(from_actor, unique, on_delete = Restrict)]
    owner: Ref<User>,
    #[column(label = "명찰 이름", max_len = 48)]
    badge_name: String,
    #[column(label = "자기소개", multiline)]
    introduction: Option<String>,
    version: Revision,
}

impl Policy for Profile {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        actor
            .and_then(Actor::key_for::<User>)
            .map_or_else(Filter::none, |owner| Self::OWNER.belongs_to(owner))
    }

    fn can_create(actor: &Actor) -> bool {
        actor.key_for::<User>().is_some()
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        matches!(action, Action::Edit | Action::Delete)
            && actor.key_for::<User>() == Some(self.owner.id())
    }
}

pub(super) fn register(app: App) -> App {
    let profiles = Resource::<Profile>::new()
        .name("agenda.profiles")
        .api("/api/profiles/");
    #[cfg(feature = "html")]
    let (app, profiles) = (
        app.profile_route("agenda.profile"),
        profiles.pages("/profiles/").view(Route::list_page(
            "agenda.profile",
            "/profile/",
            my_profile,
        )),
    );
    app.account_display(|_, username| format!("@{username}"))
        .mount(profiles)
}

#[cfg(feature = "html")]
async fn my_profile(view: ListView<Profile>) -> Result<Response> {
    // The route takes no account ID. The owner is the current session and
    // the unique foreign key also prevents two simultaneous first submissions.
    let page = view.objects().page(1).await?;
    let url = match page.items.first().and_then(|row| row["id"].as_str()) {
        Some(id) => view.url_for("agenda.page_profiles_edit", &[("id", id)])?,
        None => view.url_for("agenda.page_profiles_new", &[])?,
    };
    Response::redirect(&url)
}
