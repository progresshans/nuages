use crate::Note;
use nuages::prelude::*;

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

pub(super) fn notes() -> Resource<Note> {
    Resource::new()
        .name("notes.entries")
        .api("/api/notes/")
        .search(Note::TITLE)
        .order_by(|row| row.id)
}
