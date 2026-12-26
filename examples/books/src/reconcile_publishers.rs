//! Version 1. Run with writers stopped until the following column removal
//! finishes. Fail without rewriting either an old name or a newer link.
use nuages::prelude::*;
use std::collections::{HashMap, hash_map::Entry};

const BOOK: &str = "library.Book";
const PUBLISHER: &str = "library.Publisher";

pub(super) async fn reconcile(mut db: Historical<'_>) -> Result<()> {
    db.field(BOOK, "publisher")?;
    if db.related_model(BOOK, "press_id")? != PUBLISHER {
        return Err(Error::Schema(
            "unexpected library.Book.press_id target".into(),
        ));
    }
    let mut after = None;
    loop {
        let page = db.page(BOOK, after, 128).await?;
        if page.is_empty() {
            return Ok(());
        }
        let mut linked = HashMap::new();
        for book in page {
            after = Some(book.id());
            let source = book
                .text("publisher")?
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let mismatch = || {
                Error::Schema(format!(
                    "library.Book {} has an unreconciled publisher. Review both values before removing the source",
                    book.id()
                ))
            };
            let Some(id) = book.reference("press_id")? else {
                if source.is_some() {
                    return Err(mismatch());
                }
                continue;
            };
            // Books created after the split can have a link and no old text.
            let linked_name = match linked.entry(id) {
                Entry::Occupied(slot) => slot.into_mut(),
                Entry::Vacant(slot) => {
                    let publisher = match db.get(PUBLISHER, id).await {
                        Err(Error::NotFound) => return Err(mismatch()),
                        result => result?,
                    };
                    slot.insert(publisher.text("name")?.ok_or_else(mismatch)?.to_owned())
                }
            };
            if source.is_some_and(|name| name != linked_name.as_str()) {
                return Err(mismatch());
            }
        }
    }
}
