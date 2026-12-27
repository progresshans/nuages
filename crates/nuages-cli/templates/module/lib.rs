//! Owner-scoped entries. The host supplies its accounts, database and migrations.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "__MODULE__.Entry", table = "__MODULE___entry", audit = Required, index(owner))]
#[schema(fields(id, title, body, version))]
pub struct Entry {
    pub id: Key<Self>,
    #[column(from_actor, on_delete = Restrict)]
    pub owner: Ref<User>,
    pub title: String,
    #[column(multiline)]
    pub body: Option<String>,
    pub version: Revision,
}

impl Policy for Entry {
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

/// Register this installer once with the host application's App::module.
pub fn install(app: App) -> App {
    let entries = Resource::<Entry>::new()
        .name("__MODULE__.entries")
        .api("/api/__SLUG__/")
        .search(Entry::TITLE);
    #[cfg(feature = "html")]
    let entries = entries.pages("/__SLUG__/");
    app.mount(entries)
}
