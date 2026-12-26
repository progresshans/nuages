//! Version 1. Keep this file self-contained: it is replayed using the snapshot
//! after the press column was added, even when the application changes later.
use nuages::prelude::*;
use std::collections::HashMap;

const BOOK: &str = "library.Book";
const PUBLISHER: &str = "library.Publisher";

pub(super) async fn split(mut db: Historical<'_>) -> Result<()> {
    let max = db
        .field(PUBLISHER, "name")?
        .max_len
        .ok_or(Error::Internal)?;
    let mut after = None;
    loop {
        let page = db.page(BOOK, after, 128).await?;
        if page.is_empty() {
            return Ok(());
        }
        let mut publishers = HashMap::new();
        for book in page {
            after = Some(book.id());
            let Some(name) = book
                .text("publisher")?
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if name.chars().count() > max {
                return Err(Error::Schema(format!(
                    "library.Book {} publisher exceeds {max} characters. Review the source and retry",
                    book.id()
                )));
            }
            if let Some(existing) = book.reference("press_id")? {
                if db.get(PUBLISHER, existing).await?.text("name")? != Some(name) {
                    return Err(Error::Schema(format!(
                        "library.Book {} already references a different publisher",
                        book.id()
                    )));
                }
                continue;
            }
            let id = if let Some(&id) = publishers.get(name) {
                id
            } else {
                let value = HistoricalValue::Text(name.to_owned());
                let id = match db.find(PUBLISHER, "name", value.clone()).await? {
                    Some(row) => row.id(),
                    None => db.insert(PUBLISHER, &[("name", value)]).await?,
                };
                publishers.insert(name.to_owned(), id);
                id
            };
            db.update(BOOK, book.id(), &[("press_id", HistoricalValue::Key(id))])
                .await?;
        }
    }
}
