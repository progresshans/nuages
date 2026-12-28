use super::{Flags, Full, Offer};
use nuages::{data::measure_queries, prelude::*};
use serde_json::Value;

pub(super) async fn deep_page(app: &Application, expected: &Value) -> Result<()> {
    let key = CursorKey::generate()?;
    let mut tx = app.snapshot().await?;
    let mut offers = tx
        .resource_for::<Offer, Flags>("catalog.feedback")?
        .filter(Offer::MEMO.eq("review".into()));
    // Walk the real continuations. Only page 200 is measured. This is a
    // forward read, not a random jump with an offset or a synthetic token.
    let mut next = None;
    for _ in 1..200 {
        let page = offers.cursor_page(&key, next.as_deref()).await?;
        assert_eq!(page.items.len(), 20);
        assert!(page.next.is_some());
        next = page.next;
    }
    let (last, stats) = measure_queries(offers.cursor_page(&key, next.as_deref())).await;
    let last = last?;
    assert_eq!((stats.statements, stats.rows_returned), (1, 21));
    assert_eq!(last.items, expected["items"].as_array().unwrap().as_slice());
    assert!(last.next.is_some());
    tx.commit().await
}

pub(super) async fn callbacks(app: &Application) -> Result<()> {
    let key = CursorKey::generate()?;
    let mut tx = app.snapshot().await?;
    let mut offers = tx
        .resource::<Offer>("catalog.feedback")?
        .filter(Offer::MEMO.eq("review".into()));
    let first = offers.cursor_page(&key, None).await?;
    assert_eq!(first.items, offers.page(1).await?.items);
    let token = first.next.as_deref().unwrap();
    let second = offers.cursor_page(&key, Some(token)).await?;
    assert_eq!(second.items, offers.page(2).await?.items);
    assert!(second.next.is_some());

    // Hidden inputs, sort changes and changed predicates fail before a read.
    let ((), stats) = measure_queries(async {
        assert!(matches!(
            offers
                .refine(Offer::ENABLED.eq(true))
                .cursor_page(&key, Some(token))
                .await,
            Err(Error::Invalid("cursor"))
        ));
        assert!(matches!(
            offers
                .order_by(Offer::ID.asc())
                .cursor_page(&key, Some(token))
                .await,
            Err(Error::Invalid("cursor"))
        ));
    })
    .await;
    assert_eq!(stats.statements, 0);
    for order in [Offer::MEMO.desc(), Offer::NOTE.asc()] {
        let mut sorted = tx.resource::<Offer>("catalog.feedback")?.order_by(order);
        let (result, stats) = measure_queries(sorted.cursor_page(&key, None)).await;
        assert!(matches!(result, Err(Error::Invalid(_) | Error::Forbidden)));
        assert_eq!(stats.statements, 0);
    }
    let mut preview = tx
        .resource::<Offer>("catalog.preview")?
        .filter(Offer::MEMO.eq("review".into()));
    let last = preview.cursor_page(&key, None).await?;
    assert_eq!(last.items.len(), 5);
    assert!(
        last.next.is_none(),
        "a hidden last row must not expose a continuation"
    );
    tx.commit().await
}

pub(super) async fn opaque_mask(app: &Application) -> Result<()> {
    let key = CursorKey::generate()?;
    let mut tx = app.snapshot().await?;
    let mut offers = tx.resource_for::<Offer, Full>("catalog.feedback")?;
    let (result, stats) = measure_queries(offers.cursor_page(&key, None)).await;
    assert!(matches!(result, Err(Error::Invalid(_))));
    assert_eq!(stats.statements, 0);
    tx.commit().await
}
