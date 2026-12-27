//! Start Books with the optional acquisition register.
fn main() -> nuages::Result<()> {
    books_app::with_acquisitions().run()
}
