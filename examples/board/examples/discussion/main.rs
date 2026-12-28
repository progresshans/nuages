mod comments;

fn main() -> nuages::Result<()> {
    // The local example expires continuations when the process restarts.
    comments::with_feed(nuages::data::CursorKey::generate()?).run()
}
