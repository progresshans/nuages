//! Run this variant's migration commands before starting the preferences API.
#[path = "preferences/app.rs"]
mod preferences;

fn main() -> nuages::Result<()> {
    preferences::app().run()
}
