use crate::models::{Question, QuestionQueries, Topic};
use nuages::prelude::*;

schema!(TopicName for Topic, fields(id, name), read_only);
pub const QUESTIONS: ResourceHandle<Question> = ResourceHandle::new("desk.questions");

/// Reuse either the authorized list view or its snapshot in a compact picker.
pub async fn suggestions(
    questions: impl ReadScope<Question>,
    term: &str,
) -> Result<Vec<(Key<Question>, String)>> {
    questions
        .matching_subject(term)
        .order_by(|q| q.id)
        .values(|q| (q.id, q.subject))
        .limit(5)
        .await
}

pub(super) fn install(app: App) -> App {
    app.mount(topics()).mount(questions())
}

fn topics() -> Resource<Topic> {
    Resource::new()
        .name("desk.topics")
        .default_api()
        .admin(Admin::default().label("Topics"))
}

fn topic_picker() -> RelationView<Topic> {
    Resource::new().read_as::<TopicName>().picker(Topic::NAME)
}

fn questions() -> Resource<Question> {
    QUESTIONS
        .builder()
        .nested(Question::TOPIC, topic_picker())
        .default_api()
        .default_pages()
        .admin(Admin::default().label("Questions"))
        .order_by(|row| row.id)
        .notify_on_create()
}
