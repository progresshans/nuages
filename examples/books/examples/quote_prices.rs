//! Select the exact Books binary stage matching the recorded schema.
use books_app::quotes::Stage;
fn main() -> nuages::Result<()> {
    let stage = match std::env::var("BOOKS_QUOTE_STAGE").as_deref() {
        Ok("portable") => Stage::Portable,
        Ok("both") => Stage::Both,
        Ok("native") => Stage::Native,
        _ => {
            return Err(nuages::Error::Invalid(
                "set BOOKS_QUOTE_STAGE to portable, both or native",
            ));
        }
    };
    stage.app().run()
}
