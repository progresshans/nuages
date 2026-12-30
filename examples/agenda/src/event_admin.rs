//! Event editors can change the schedule. Viewers can download the pending list.
use super::{Event, editor};
use nuages::prelude::*;

pub(super) fn attach(events: Resource<Event>) -> Resource<Event> {
    events
        .admin(settings())
        .admin_page_for("inquiries", "문의함", editor, inbox)
        .admin_page("pending", "승인 대기 행사 JSON", pending)
}

fn settings() -> Admin<Event> {
    Admin::at("/admin/events/")
        .label("행사 관리")
        .column(Event::TITLE)
        .column(Event::ROOM)
        .column(Event::TRACK)
        .column(Event::SEATS)
        .column(Event::APPROVED)
        .search(Event::TITLE)
        .search(Event::ROOM)
        .filter_by(Event::TRACK)
        .filter_by(Event::SEATS)
        .filter_by(Event::APPROVED)
        .sortable(Event::TITLE)
        .sortable(Event::ROOM)
        .sortable(Event::SEATS)
        .history()
        .list_edit(Event::TITLE)
}

async fn inbox(view: ListView<Event>) -> Result<Response> {
    Response::redirect(&view.page_url(view.page()?, "inquiry.inbox", &[], &[])?)
}

async fn pending(view: ListView<Event>) -> Result<Response> {
    let pending = view
        .objects()
        .filter_expr(Event::APPROVED.is_null())
        .page(view.page()?)
        .await?;
    Response::json_attachment("pending-events.json", pending)
}
