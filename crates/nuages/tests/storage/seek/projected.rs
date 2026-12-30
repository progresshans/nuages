use super::*;
mod sets;

pub(super) async fn check(
    tx: &mut Transaction,
    query: &QuerySet<Entry>,
    key: &CursorKey,
    expected: &[UuidKey<Entry>],
) -> Result<String> {
    let e = Entry::cols();
    sets::check(tx, query).await?;
    let keys = query.project(e.id);
    let stream = keys.preview_stream(tx)?;
    let cursor = keys.preview_cursor(tx, key, None, 2)?;
    for sql in [&stream.sql, &cursor.sql] {
        assert!(!sql.contains("note") && !sql.contains("q0.*"), "{sql}");
    }
    // The cursor retains its own typed boundary when the output omits the
    // nullable weight, the label, or even the primary key.
    let first = keys.cursor_page(tx, key, None, 2).await?;
    assert_eq!(first.items, expected[..2]);
    let next = first.next.unwrap();
    let listed = query.project((e.weight, e.label.length()));
    assert!(matches!(
        listed.cursor_page(tx, key, Some(&next), 2).await,
        Err(Error::Invalid("cursor"))
    ));
    let page = listed.cursor_page(tx, key, None, 4).await?;
    let last = listed.cursor_page(tx, key, page.next.as_deref(), 4).await?;
    assert_eq!(last.items, [(None, 1), (None, 1)]);
    assert!(last.next.is_none());
    assert!(
        query
            .project(e.note)
            .preview_cursor(tx, key, None, 2)
            .is_err()
    );
    assert!(query.project(e.note).preview_stream(tx).is_err());
    assert!(keys.cursor_page(tx, key, None, 0).await.is_err());
    let mut ids = vec![];
    let count = keys
        .stream(tx, |id| {
            ids.push(id);
            std::future::ready(Ok(()))
        })
        .await?;
    assert_eq!(count as usize, expected.len());
    assert_eq!(ids, expected);
    let all = Entry::query();
    let distinct = all
        .project(e.weight)
        .distinct()
        .order_by_expr(e.weight.desc().nulls_first())
        .limit(2);
    let mut weights = Vec::new();
    assert_eq!(
        distinct
            .stream(tx, |value| {
                weights.push(value);
                std::future::ready(Ok(()))
            })
            .await?,
        2
    );
    assert_eq!(weights, [None, Some(3)]);
    Ok(next)
}
