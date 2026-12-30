use nuages::prelude::*;

#[derive(Model)]
#[model(name = "desk.Topic", table = "desk_topic")]
#[schema(fields(id, name, version))]
pub struct Topic {
    pub id: Key<Self>,
    #[column(unique, max_len = 80)]
    pub name: String,
    pub version: Revision,
}

impl Policy for Topic {
    const STAFF_PERMISSIONS: bool = true;

    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some() {
            Filter::all()
        } else {
            Filter::none()
        }
    }
}

#[derive(Model)]
#[model(name = "desk.Question", table = "desk_question")]
#[schema(fields(id, topic(create_only), subject, body, version))]
pub struct Question {
    pub id: Key<Self>,
    #[column(from_actor, on_delete = Restrict)]
    owner: Ref<User>,
    #[column(label = "Topic", on_delete = Restrict)]
    pub topic: Ref<Topic>,
    #[column(label = "Subject", max_len = 120)]
    pub subject: String,
    #[column(label = "Question", multiline, max_len = 2000)]
    pub body: String,
    pub version: Revision,
}

#[queryset(Question)]
impl QuestionQueries {
    pub fn matching_subject(self, term: &str) -> Self {
        self.filter(|q| q.subject.contains(term))
    }
}

impl Policy for Question {
    const STAFF_PERMISSIONS: bool = true;

    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        match actor {
            Some(a) if Self::can_admin(a) => Filter::all(),
            Some(a) => a
                .key_for::<User>()
                .map_or_else(Filter::none, |id| Self::OWNER.belongs_to(id)),
            None => Filter::none(),
        }
    }

    fn can_create(actor: &Actor) -> bool {
        // Desk operators use their assigned CRUD grants on every surface.
        if Self::can_admin(actor) {
            actor.can_model::<Self>(Permission::Add)
        } else {
            actor.key_for::<User>().is_some()
        }
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        action == Action::Edit
            && if Self::can_admin(actor) {
                actor.can_model::<Self>(Permission::Change)
            } else {
                actor.key_for::<User>() == Some(self.owner.id())
            }
    }
}
