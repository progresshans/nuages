use nuages::prelude::*;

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
        .api("/api/notes/")
        .search(Note::TITLE)
        .order_by(Note::ID.desc())
}
