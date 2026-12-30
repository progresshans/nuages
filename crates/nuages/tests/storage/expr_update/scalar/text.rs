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
            l.aisle.length(),
            l.aisle.byte_length(),
            l.aisle.position("_🍇%"),
            l.aisle.position("A한_🍇%A"),
        ))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(lengths.items, [(7, 12, 3, 0)]);
    let labels = lines
        .project((
            suffix(l.aisle.expr()),
            l.aisle.replace("", "unchanged"),
            l.aisle.substr(2, 0),
            l.caption.concat(l.aisle).length(),
        ))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(
        labels.items,
        [("한 🍇!".into(), input.into(), String::new(), None)]
    );
    let secret = "x_'%";
    let bound = lines.refine(l.aisle.concat(secret).position(secret).eq(8));
    let preview = tx.preview_all(&bound)?;
    assert!(!preview.sql.contains(secret));
    assert_eq!(tx.count(&bound).await?, 1);
    let invalid = lines.refine(l.aisle.substr(0, 1).eq(String::new()));
    assert!(matches!(tx.preview_all(&invalid), Err(Error::Invalid(_))));
    let hidden = l.aisle.replace("absent", l.cost.expr().as_text());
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
    edges(&mut tx).await?;
    tx.rollback().await
}

async fn edges(tx: &mut Transaction) -> Result<()> {
    let l = Line::cols();
    let input = "  \tÄB한🍇_%zé  ";
    let id = tx.insert(line(input, 1, 1, None, None)).await?.id;
    let rows = Line::filter(|l| l.id.eq(id));
    let labels = rows
        .project((
            l.aisle.trim().lower(),
            l.aisle.upper().trim(),
            l.aisle.ltrim(),
            l.aisle.rtrim(),
        ))
        .page(tx, 1, 1)
        .await?;
    assert_eq!(
        labels.items,
        [(
            "\tÄb한🍇_%zé".into(),
            "\tÄB한🍇_%Zé".into(),
            "\tÄB한🍇_%zé  ".into(),
            "  \tÄB한🍇_%zé".into(),
        )]
    );
    let prefix = "  \tÄB한🍇_";
    let suffix = "🍇_%zé  ";
    let matching = rows.refine(
        l.aisle.starts_with(prefix)
            & l.aisle.ends_with(suffix)
            & l.aisle.lower().contains("b한🍇_%")
            & l.aisle.upper().rtrim().ends_with("_%Zé")
            & l.aisle.trim().starts_with("\tÄB"),
    );
    let preview = tx.preview_all(&matching)?;
    assert!(!preview.sql.contains(prefix) && !preview.sql.contains(suffix));
    assert_eq!(tx.count(&matching).await?, 1);
    for mismatch in [
        l.aisle.starts_with("  \tÄb"),
        l.aisle.starts_with("%"),
        l.aisle.ends_with("_%Zé  "),
        l.aisle.ends_with("🍇_%zé"),
        l.aisle.ends_with(&format!("a{input}")),
    ] {
        assert_eq!(tx.count(&rows.refine(mismatch)).await?, 0);
    }
    let empty = rows.refine(l.aisle.starts_with("") & l.aisle.ends_with(""));
    assert_eq!(tx.count(&empty).await?, 1);
    let missing = rows
        .project((
            l.caption.starts_with("").expr(),
            l.caption.ends_with("").expr(),
            l.caption.ltrim().lower(),
            l.caption.rtrim().upper(),
        ))
        .page(tx, 1, 1)
        .await?;
    assert_eq!(missing.items, [(None, None, None, None)]);
    for invalid in [l.aisle.starts_with("\0"), l.aisle.ends_with("\0")] {
        assert!(matches!(
            tx.preview_all(&rows.refine(invalid)),
            Err(Error::Invalid(_))
        ));
    }
    let updated = tx
        .update(
            &rows,
            id,
            None,
            vec![l.aisle.set_expr(l.aisle.trim().upper())],
        )
        .await?;
    assert_eq!(updated.aisle, "\tÄB한🍇_%Zé");
    Ok(())
}
