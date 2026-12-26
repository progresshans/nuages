use super::*;

// Application-defined functions compose typed operations. They don't need
// raw SQL, server-side registration or one callback per result row.
fn suffix(label: ValueExpr<Line, String>) -> ValueExpr<Line, String> {
    label.substr(2, 3).replace("_", " ").concat("!")
}

pub(super) async fn exercise(app: &Application, event: UuidKey<Event>) -> Result<()> {
    let mut tx = app.transaction().await?;
    tx.scope(event)?;
    let l = Line::cols();
    let input = "A한_🍇%a ";
    let id = tx.insert(line(input, 1, 1, None, None)).await?.id;
    let lines = Line::filter(|l| l.id.eq(id));
    let lengths = lines
        .project((
            l.aisle.expr().length(),
            l.aisle.expr().byte_length(),
            l.aisle.expr().position("_🍇%"),
            l.aisle.expr().position("A한_🍇%A"),
        ))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(lengths.items, [(7, 12, 3, 0)]);
    let labels = lines
        .project((
            suffix(l.aisle.expr()),
            l.aisle.expr().replace("", "unchanged"),
            l.aisle.expr().substr(2, 0),
            l.caption.expr().concat(l.aisle).length(),
        ))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(
        labels.items,
        [("한 🍇!".into(), input.into(), String::new(), None)]
    );
    let secret = "x_'%";
    let bound = lines.refine(l.aisle.expr().concat(secret).position(secret).eq(8));
    let preview = tx.preview_all(&bound)?;
    assert!(!preview.sql.contains(secret));
    assert_eq!(tx.count(&bound).await?, 1);
    let invalid = lines.refine(l.aisle.expr().substr(0, 1).eq(String::new()));
    assert!(matches!(tx.preview_all(&invalid), Err(Error::Invalid(_))));
    let hidden = l.aisle.expr().replace("absent", l.cost.expr().as_text());
    assert!(matches!(
        lines.project(hidden).page(&mut tx, 1, 1).await,
        Err(Error::Forbidden)
    ));
    let updated = tx
        .update(
            &lines,
            id,
            None,
            vec![l.aisle.set_expr(suffix(l.aisle.expr()))],
        )
        .await?;
    assert_eq!(updated.aisle, "한 🍇!");
    tx.rollback().await
}
