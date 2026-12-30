use super::{Flags, Full, Offer};
use nuages::{data::measure_queries, prelude::*};
use serde_json::Value;

pub(super) async fn deep_page(app: &Application, expected: &Value) -> Result<()> {
    let key = CursorKey::generate()?;
    let mut tx = app.snapshot().await?;
    let mut offers = tx
        .resource_for::<Offer, Flags>("catalog.feedback")?
        .filter_expr(Offer::MEMO.eq("review"));
    let next = position(&mut offers, &key).await?;
    let (last, stats) = measure_queries(offers.cursor_page(&key, Some(&next))).await;
    let last = last?;
    assert_eq!((stats.statements, stats.rows_returned), (1, 21));
    assert_eq!(last.items, expected["items"].as_array().unwrap().as_slice());
    assert!(last.next.is_some());
    tx.commit().await
}

// Walk the real continuations before measuring page 200. The published
// scope starts at ID 3, and every eighth memo is hidden.
pub(super) async fn position<Site: 'static>(
    offers: &mut nuages::ResourceQuery<'_, Offer, Site>,
    key: &CursorKey,
) -> Result<String>
where
    Offer: Policy<Site>,
{
    let mut ids = (3..=4802).rev().filter(|id| id % 8 != 0);
    let mut next = None;
    for _ in 1..200 {
        let page = offers.cursor_page(key, next.as_deref()).await?;
        assert_eq!(page.items.len(), 20);
        for row in page.items {
            assert_eq!(row["id"], ids.next().unwrap().to_string());
        }
        assert!(page.next.is_some());
        next = page.next;
    }
    next.ok_or(Error::Internal)
}

pub(super) async fn callbacks(app: &Application) -> Result<()> {
    let key = CursorKey::generate()?;
    let mut tx = app.snapshot().await?;
    // This registration uses callbacks. The same model and name do not
    // authorize reading through the flag-based policy used on reopen.
    assert!(matches!(
        tx.resource_for::<Offer, Flags>("catalog.feedback"),
        Err(Error::Forbidden)
    ));
    let mut offers = tx
        .resource::<Offer>("catalog.feedback")?
        .filter_expr(Offer::MEMO.eq("review"));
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
                .order_by_expr(Offer::ID.asc())
                .cursor_page(&key, Some(token))
                .await,
            Err(Error::Invalid("cursor"))
        ));
    })
    .await;
    assert_eq!(stats.statements, 0);
    // Keep the model, policy, filters and sort identical but switch mounts.
    let mut other = tx
        .resource::<Offer>("catalog.offers")?
        .filter_expr(Offer::MEMO.eq("review"))
        .order_by_expr(Offer::ID.desc());
    let (result, stats) = measure_queries(other.cursor_page(&key, Some(token))).await;
    assert!(matches!(result, Err(Error::Invalid("cursor"))));
    assert_eq!(stats.statements, 0);
    for order in [Offer::MEMO.desc(), Offer::NOTE.asc()] {
        let mut sorted = tx
            .resource::<Offer>("catalog.feedback")?
            .order_by_expr(order);
        let (result, stats) = measure_queries(sorted.cursor_page(&key, None)).await;
        assert!(matches!(result, Err(Error::Invalid(_) | Error::Forbidden)));
        assert_eq!(stats.statements, 0);
    }
    let mut preview = tx
        .resource::<Offer>("catalog.preview")?
        .filter_expr(Offer::MEMO.eq("review"));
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
