//! Both staff screens use the same protected resources as the public site.
use crate::models::{Question, Topic};
use nuages::prelude::*;

pub(super) fn topics() -> Admin<Topic> {
    Admin::default().label("Topics")
}

pub(super) fn questions() -> Admin<Question> {
    Admin::default().label("Questions")
}
