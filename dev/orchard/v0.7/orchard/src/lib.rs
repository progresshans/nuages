use nuages::prelude::*;
mod supplies;
mod tickets;

/// The owner comes from the signed-in account. Clients can only set title
/// and content, and must supply the current revision when editing.
#[derive(Model)]
#[model(name = "notes.Note", table = "notes_note")]
#[schema(fields(id, title, content, version))]
pub struct Note {
    pub id: Key<Self>,
    #[column(label = "Title", max_len = 120)]
    pub title: String,
    #[column(label = "Content", multiline)]
    pub content: String,
    #[column(from_actor, on_delete = Restrict)]
    pub owner: Ref<User>,
    pub version: Revision,
}

impl Policy for Note {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        actor
            .and_then(Actor::key_for::<User>)
            .map_or_else(Filter::none, |id| Self::OWNER.belongs_to(id))
    }

    fn can_create(actor: &Actor) -> bool {
        actor.key_for::<User>().is_some()
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        matches!(action, Action::Edit | Action::Delete)
            && actor.key_for::<User>() == Some(self.owner.id())
    }
}

fn notes() -> Resource<Note> {
    Resource::new()
        .name("notes.entries")
        .operation_prefix("notes.entries")
        .api("/api/notes/")
        .search(Note::TITLE)
        .order_by(Note::ID.desc())
}

pub fn app() -> App {
    App::new("Orchard")
        .locale(
            Locale::new("ko", "한국어")
                .message("field.subject", "수리 요청")
                .message("field.location", "위치")
                .message("field.details", "증상과 요청 사항")
                .message("field.asset_tag", "자산 태그")
                .message("field.follow_up", "희망 방문일")
                .message("field.estimated_cost", "예상 수리비 (USD)")
                .message(
                    "error.negative_estimate",
                    "예상 수리비는 0 이상이어야 합니다.",
                )
                .message("field.priority", "우선순위")
                .message("field.status", "상태")
                .message(
                    "error.invalid_asset_tag",
                    "PR-209처럼 영문과 숫자를 사용하고 구분할 때는 하이픈을 넣어 주세요.",
                ),
        )
        .locale(Locale::new("en", "English").message(
            "error.invalid_asset_tag",
            "Use letters and numbers separated by single hyphens, for example PR-209.",
        ))
        .commands()
        .health_checks("/ops/", std::time::Duration::from_secs(2))
        .admin_site("/admin/")
        .accounts(
            Accounts::username()
                .signup()
                .password_confirmation()
                // All other processes have already installed the compatible reader.
                .rehash_from(PasswordProfile::Argon2id19MiB),
        )
        .mount(notes().pages("/notes/"))
        .module("requests_log", requests_log::install)
        .module("orchard", tickets::install)
        .module("supplies", supplies::install)
}
