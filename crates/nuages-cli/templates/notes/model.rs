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
