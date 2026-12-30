use super::*;
use nuages::data::measure_queries;

pub(super) async fn exercise(tx: &mut Transaction, visible: &QuerySet<Talk>) -> Result<()> {
    let ordered = visible.clone().order_by(|c| c.title.asc());
    let selected = ordered.project_with(|c| (c.title, c.rating, c.title.length().named("letters")));
    let preview = selected.preview_stream(tx)?;
    assert_eq!(preview.bind_count, 2); // visibility and organization
    assert!(preview.sql.contains("letters") && !preview.sql.contains("cost"));
    let (rows, stats) = measure_queries(selected.all(tx)).await;
    let rows = rows?;
    assert_eq!((stats.statements, stats.rows_returned), (1, 4));
    assert_eq!(
        rows,
        [
            ("Late".to_owned(), None, 4),
            ("Quartet".to_owned(), Some(4), 7),
            ("Swing".to_owned(), Some(5), 5),
            ("Waltz".to_owned(), Some(5), 5),
        ]
    );
    let key = CursorKey::generate()?;
    let first = selected.cursor_page(tx, &key, None, 2).await?;
    assert_eq!(first.items, rows[..2]);
    let next = selected
        .cursor_page(tx, &key, first.next.as_deref(), 2)
        .await?;
    assert_eq!(next.items, rows[2..]);
    assert_eq!(
        ordered.project(Talk::ID).all(tx).await?,
        tx.keys(&ordered).await?
    );

    // A projection inherits explicit keys, not the source's implicit ID.
    let by_rating = visible.clone().order_by(|c| (c.rating, c.title.asc()));
    let titles = by_rating.project(Talk::TITLE);
    assert_eq!(titles.all(tx).await?, ["Swing", "Waltz", "Quartet", "Late"]);
    // A replacement on a projection can only reference selected outputs.
    // Apply source-only keys to the model before narrowing the selection.
    assert!(matches!(
        titles
            .order_by(|t| (t.rating, t.title.asc()))
            .preview_stream(tx),
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        titles.order_by(|c| c.title.asc()).all(tx).await?,
        ["Late", "Quartet", "Swing", "Waltz"]
    );
    // Inherited title isn't part of the distinct tuple. Replacing the
    // order must discard it, but inheritance still requires validation.
    let ratings = ordered.project_with(|c| c.rating);
    assert!(ratings.distinct().preview_stream(tx).is_err());
    let top = ratings
        .distinct()
        .order_by_expr(Talk::RATING.desc().nulls_first())
        .limit(2);
    let (values, stats) = measure_queries(top.all(tx)).await;
    assert_eq!(values?, [None, Some(5)]);
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));
    let union = ratings
        .union_all(ratings)
        .order_by(|c| c.rating.asc())
        .order_by_expr(Talk::RATING.desc())
        .limit(5);
    let (values, stats) = measure_queries(union.all(tx)).await;
    assert_eq!(values?, [Some(5), Some(5), Some(5), Some(5), Some(4)]);
    assert_eq!((stats.statements, stats.rows_returned), (1, 5));

    // Even a zero limit or a denied branch must validate before dispatch.
    let (_, stats) = measure_queries(async {
        assert!(matches!(
            visible.project_with(|c| c.cost).limit(0).all(tx).await,
            Err(Error::Forbidden)
        ));
        let hidden = Pending::query();
        assert!(matches!(
            visible
                .project_with(|c| c.event)
                .union(hidden.project(Pending::EVENT))
                .all(tx)
                .await,
            Err(Error::Forbidden)
        ));
    })
    .await;
    assert_eq!(stats.statements, 0);
    Ok(())
}
