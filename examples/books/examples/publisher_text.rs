//! The previous application used one optional free-text field per book.
#[path = "publisher_text/app.rs"]
mod previous;

fn main() -> nuages::Result<()> {
    previous::app().run()
}
