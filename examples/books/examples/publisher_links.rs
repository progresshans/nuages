//! Run migration commands at the point where both publisher columns exist.
fn main() -> nuages::Result<()> {
    books_app::publisher_links().run()
}
