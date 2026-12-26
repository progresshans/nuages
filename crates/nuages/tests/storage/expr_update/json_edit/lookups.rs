use super::*;

pub(super) async fn exercise(app: &Application, event: UuidKey<Event>, engine: &str) -> Result<()> {
    let mut tx = app.transaction().await?;
    tx.scope(event)?;
    let c = Layout::cols();
    let doc = JsonDocument::from_value(json!({
        "0": "object", "row": [{"name": "서울", "a.b": 9007199254740993_i64}],
        "hidden": null, "active": false, "list": ["42", 4.5, true, -4],
        "untrusted_'$*": 9223372036854775808_u64
    }))?;
    let stored = tx
        .insert(vec![c.seats.set(doc.clone()), c.internal.set(doc)])
        .await?;
    let q = Layout::filter(|l| l.id.eq(stored.id));
    let path = JsonPath::new().key("row").index(0);
    let name = c.seats.json_path(&path.clone().key("name"));
    let amount = c.seats.json_path(&path.key("a.b"));
    let active = c.seats.expr().json_path(&JsonPath::new().key("active"));
    let row = q
        .project((name.text(), amount.integer(), active.boolean(), name.kind()))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(
        row.items,
        [(
            Some("서울".to_owned()),
            Some(9007199254740993_i64),
            Some(false),
            Some("string".to_owned())
        )]
    );
    assert_eq!(
        tx.count(&q.refine(name.text().eq(Some("서울".into())) & amount.integer().gt(2)))
            .await?,
        1
    );

    let object = c.seats.json_path(&JsonPath::new().key("0"));
    let not_an_array = c.seats.json_path(&JsonPath::new().index(0));
    let absent = c.seats.json_path(&JsonPath::new().key("list").key("0"));
    let nil = c.seats.json_path(&JsonPath::new().key("hidden"));
    let missing_doc = c.note.json_path(&JsonPath::new());
    let present = object.exists()
        & not_an_array.is_missing()
        & absent.is_missing()
        & nil.exists()
        & nil.is_json_null()
        & !missing_doc.exists()
        & !missing_doc.is_missing()
        & !missing_doc.is_json_null();
    assert_eq!(tx.count(&q.refine(present)).await?, 1);
    let list = |i| c.seats.json_path(&JsonPath::new().key("list").index(i));
    let row = q
        .project((
            list(0).integer(),
            list(1).integer(),
            list(2).boolean(),
            list(3).integer(),
        ))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(row.items, [(None, None, Some(true), Some(-4))]);
    let key = "untrusted_'$*";
    let large = c.seats.json_path(&JsonPath::new().key(key));
    let predicate = large.exists() & large.integer().is_null() & large.text().is_null();
    let oversized = q.refine(predicate);
    assert!(!tx.preview_all(&oversized)?.sql.contains(key));
    assert_eq!(tx.count(&oversized).await?, 1);

    // Unlike numeric JSON -0, the text token "-0" is noncanonical. A
    // constant expression should behave like a stored value on PostgreSQL.
    let strings = q
        .project((
            ValueExpr::literal("-0".to_owned()).try_integer(),
            ValueExpr::literal("1e+2".to_owned()).try_integer(),
            ValueExpr::literal("9223372036854775808".to_owned()).try_integer(),
            ValueExpr::literal("-9223372036854775808".to_owned()).try_integer(),
        ))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(strings.items, [(None, None, None, Some(i64::MIN))]);
    let numbers: JsonDocument = r#"[-0,"-0",1e2,9223372036854775807]"#.parse()?;
    let number = |i| {
        ValueExpr::<Layout, _>::literal(numbers.clone())
            .json_path(&JsonPath::new().index(i))
            .integer()
    };
    let values = q
        .project((number(0), number(1), number(2), number(3)))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(values.items, [(Some(0), None, None, Some(i64::MAX))]);

    let private = c.internal.json_path(&JsonPath::new()).exists();
    assert!(matches!(
        tx.preview_all(&q.refine(private)),
        Err(Error::Forbidden)
    ));
    let invalid = c.seats.json_path(&JsonPath::new().key("key\0")).exists();
    assert!(matches!(
        tx.preview_all(&q.refine(invalid)),
        Err(Error::Invalid(_))
    ));
    escaped_members(&mut tx, engine).await?;
    tx.rollback().await
}

async fn escaped_members(tx: &mut Transaction, engine: &str) -> Result<()> {
    let c = Layout::cols();
    let doc: JsonDocument = r#"{
        "a":[{"x\u0000y":99,"x":42,"z\u0000":false}],
        "note":"nul\u0000here","plain":"a","literal":"\\u0000","slash":"\\0"
    }"#
    .parse()?;
    let inserted = tx
        .insert(vec![c.seats.set(doc.clone()), c.internal.set(doc.clone())])
        .await?;
    let q = Layout::filter(|l| l.id.eq(inserted.id));
    let path = JsonPath::new().key("a").index(0);
    let x = c.seats.json_path(&path.clone().key("x"));
    let z = c.seats.json_path(&path.key("z"));
    assert_eq!(
        tx.count(&q.refine(x.integer().eq(Some(42)) & z.is_missing()))
            .await?,
        1
    );

    let at = |key| c.seats.json_path(&JsonPath::new().key(key));
    let note = at("note");
    let projected = q
        .project((
            note.kind(),
            note.text(),
            at("literal").text(),
            at("slash").text(),
        ))
        .page(tx, 1, 1)
        .await?;
    assert_eq!(
        projected.items,
        [(
            Some("string".into()),
            None,
            Some(r"\u0000".into()),
            Some(r"\0".into())
        )]
    );
    let binary = q.refine(at("plain").text().lt("Z".into()));
    assert_eq!(tx.count(&binary).await?, 0);
    if engine == "postgresql" {
        assert!(tx.preview_all(&binary)?.sql.contains("COLLATE \"C\""));
    }
    assert_eq!(tx.one(&q).await?.seats, doc);
    Ok(())
}
