//! Lantern. A signed-in visitor asks a question. Staff can edit the question
//! at the desk and inspect its change history.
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

schema!(TopicName for Topic, fields(id, name), read_only);
pub const QUESTIONS: ResourceHandle<Question> = ResourceHandle::new("desk.questions");

pub fn app() -> App {
    App::new("Lantern")
        .accounts(Accounts::username().signup().password_confirmation())
        .commands()
        .admin_site("/admin/")
        .mount(
            Resource::<Topic>::new()
                .name("desk.topics")
                .api("/api/topics/")
                .admin(Admin::at("/admin/topics/").label("Topics")),
        )
        .mount(
            QUESTIONS
                .builder()
                .nested_with_picker(
                    Question::TOPIC,
                    Resource::new().read_as::<TopicName>(),
                    Topic::NAME,
                )
                .api("/api/questions/")
                .pages("/questions/")
                .admin(Admin::at("/admin/questions/").label("Questions"))
                .order_by(Question::ID.desc())
                .page_size(20)
                .notify_on_create(),
        )
}
