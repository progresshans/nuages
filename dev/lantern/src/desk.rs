use crate::models::{Question, Topic};
use nuages::prelude::*;

schema!(TopicName for Topic, fields(id, name), read_only);
pub const QUESTIONS: ResourceHandle<Question> = ResourceHandle::new("desk.questions");

pub(super) fn install(app: App) -> App {
    app.mount(topics()).mount(questions())
}

fn topics() -> Resource<Topic> {
    Resource::new()
        .name("desk.topics")
        .api("/api/topics/")
        .admin(Admin::at("/admin/topics/").label("Topics"))
}

fn topic_picker() -> RelationView<Topic> {
    Resource::new().read_as::<TopicName>().picker(Topic::NAME)
}

fn questions() -> Resource<Question> {
    QUESTIONS
        .builder()
        .nested(Question::TOPIC, topic_picker())
        .api("/api/questions/")
        .pages("/questions/")
        .admin(Admin::at("/admin/questions/").label("Questions"))
        .order_by(Question::ID.desc())
        .notify_on_create()
}
