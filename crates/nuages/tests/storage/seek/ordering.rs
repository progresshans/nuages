//! The same six rows have duplicate weights, duplicate labels and two NULLs.
use super::*;

pub(super) async fn exercise(tx: &mut Transaction, key: &CursorKey, old: &str) -> Result<()> {
    // A repeated first value spans several continuations. Compare every
    // position with the unsliced SQL order, including the nullable suffix.
    for order in [Entry::LABEL.asc(), Entry::LABEL.desc()] {
        let query = Entry::query().order_by_expr((order, Entry::WEIGHT.desc().nulls_first()));
        let expected = tx.keys(&query).await?;
        let mut actual = Vec::new();
        let mut after = None;
        for _ in 0..expected.len() {
            let page = query
                .project(Entry::ID)
                .cursor_page(tx, key, after.as_deref(), 1)
                .await?;
            actual.extend(page.items);
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        assert_eq!(actual, expected);
        assert!(after.is_none());
    }
    let entries = QuerySet::new(Entry::GROUP.eq(1));
    let weight = Entry::WEIGHT.desc().nulls_first();
    let first = entries.clone().order_by_expr((weight, Entry::LABEL.asc()));
    let last = entries
        .clone()
        .order_by(|e| e.id)
        .order_by_expr((weight.nulls_last(), Entry::LABEL.asc()));
    let rows = tx.all(&first).await?;
    assert_eq!(
        rows.iter().map(|row| row.weight).collect::<Vec<_>>(),
        [None, None, Some(3), Some(1), Some(1), Some(1)]
    );
    // Explicit NULL-last is the default, but the same cursor cannot continue
    // in a different NULL order, even if it ended on a non-NULL row.
    tx.cursor_page(&last, key, Some(old), 1).await?;
    assert!(matches!(
        tx.cursor_page(&first, key, Some(old), 1).await,
        Err(Error::Invalid("cursor"))
    ));
    let mut cursor = None;
    for (i, row) in rows.iter().enumerate() {
        let page = tx.cursor_page(&first, key, cursor.as_deref(), 1).await?;
        assert_eq!(page.items[0].id, row.id);
        assert_eq!(page.next.is_some(), i + 1 < rows.len());
        cursor = page.next;
    }

    let expected = [None, Some(3), Some(1)];
    let direct = entries.clone().order_by(|e| e.id).order_by_expr(weight);
    let distinct = direct
        .project(Entry::WEIGHT)
        .distinct()
        .page(tx, 1, 3)
        .await?;
    assert_eq!(distinct.items, expected);

    let score = Entry::WEIGHT.expr().named("score");
    let projection = entries
        .project(score.clone())
        .distinct()
        .order_by_expr(score.asc().nulls_first())
        .page(tx, 1, 3)
        .await?;
    assert_eq!(projection.items, [None, Some(1), Some(3)]);
    let groups = entries
        .clone()
        .group_by_expr(score.clone())
        .order_by_expr(score.desc().nulls_first());
    assert_eq!(
        tx.grouped(groups, Entry::ID.count()).await?,
        [(None, 2), (Some(3), 1), (Some(1), 3)]
    );

    // A filtered metric can return NULL and binds its predicate on MySQL
    // each time it appears in the order.
    let maximum = Entry::WEIGHT.max().filter(Entry::WEIGHT.gte(1));
    let groups = entries
        .clone()
        .group_by(|e| e.weight)
        .order_by_expr(maximum.desc().nulls_first());
    assert_eq!(
        tx.grouped(groups, maximum).await?,
        [(None, None), (Some(3), Some(3)), (Some(1), Some(1))]
    );
    let groups = entries
        .group_by(|e| (e.weight, e.label))
        .order_by_expr(weight)
        .top_per(|e| e.weight, 1);
    let winners = tx.grouped(groups, Entry::ID.count()).await?;
    assert_eq!(
        winners.into_iter().map(|((w, _), _)| w).collect::<Vec<_>>(),
        expected
    );

    let partitions = tx
        .ranked_page(
            direct
                .project(Entry::ID)
                .partition_by(Entry::WEIGHT, Ranking::RowNumber)
                .top(1),
            1,
            3,
        )
        .await?;
    assert_eq!(
        partitions
            .items
            .iter()
            .map(|r| r.partition)
            .collect::<Vec<_>>(),
        expected
    );
    let ties = tx
        .ranked_page(
            direct
                .project(Entry::WEIGHT)
                .partition_by(Entry::GROUP, Ranking::Rank)
                .top(1),
            1,
            3,
        )
        .await?;
    assert_eq!(ties.items.len(), 2);
    assert!(ties.items.iter().all(|r| r.rank == 1 && r.value.is_none()));
    Ok(())
}
