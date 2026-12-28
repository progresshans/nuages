//! Agenda owns badge information. The authentication table and session
//! response do not acquire any of these fields.
use nuages::prelude::*;

const PROFILES: &str = "agenda.profiles";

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

/// Agenda's standard account policy, before optional badge collection.
/// Customize this value when changing capacity or storage settings.
pub fn accounts() -> Accounts {
    Accounts::username().signup().password_confirmation()
}

/// Opt in to collecting a badge at username signup. Agenda's default and
/// existing accounts keep the same owner-only profile editor.
pub fn accounts_with_profile() -> Accounts {
    accounts().signup_profile::<Profile>(
        PROFILES,
        Form::new()
            .field(Input::for_create(Profile::BADGE_NAME).trim().non_blank())
            .field(Input::for_create(Profile::INTRODUCTION)),
    )
}

pub(super) fn register(app: App) -> App {
    let profiles = Resource::<Profile>::new()
        .name(PROFILES)
        .with_schema(Schema::new().field(Profile::BADGE_NAME, FieldOptions::new().trim()))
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
    let url = match view.objects().first().await? {
        Some(row) => {
            let id = row["id"].as_str().ok_or(Error::Internal)?;
            view.url_for("agenda.page_profiles_edit", &[("id", id)])?
        }
        None => view.url_for("agenda.page_profiles_new", &[])?,
    };
    Response::redirect(&url)
}
