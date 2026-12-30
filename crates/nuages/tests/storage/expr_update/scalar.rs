//! The same expression is selected, filtered, ordered and written.
use super::*;
mod functions;
mod text;

#[derive(Model)]
#[model(name = "capacity.Line", table = "capacity_line", scope = event)]
struct Line {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    event: UuidRef<Event>,
    aisle: String,
    units: i64,
    price: i64,
    discount: Option<i64>,
    caption: Option<String>,
    #[column(private)]
    cost: i64,
}

pub(super) fn register(app: App) -> App {
    app.model::<Line>()
}

fn line(
    aisle: &str,
    units: i64,
    price: i64,
    discount: Option<i64>,
    caption: Option<&str>,
) -> Vec<Assignment<Line>> {
    vec![
        Line::AISLE.set(aisle.into()),
        Line::UNITS.set(units),
        Line::PRICE.set(price),
        Line::DISCOUNT.set(discount),
        Line::CAPTION.set(caption.map(str::to_owned)),
        Line::COST.set(1),
    ]
}

fn net() -> ValueExpr<Line, i64> {
    (Line::UNITS.expr() * Line::PRICE.expr() - Line::DISCOUNT.expr().coalesce(0)).named("net")
}

pub(super) async fn exercise(app: &Application, event: UuidKey<Event>, engine: &str) -> Result<()> {
    functions::exercise(app, event, engine).await?;
    text::exercise(app, event).await?;
    let mut other = app.transaction().await?;
    let neighbor = other
        .insert(vec![
            Event::REMAINING.set(1),
            Event::USED.set(0),
            Event::LIMIT_PER_PERSON.set(3),
            Event::LABEL.set("nearby".into()),
        ])
        .await?;
    other.scope(neighbor.id)?;
    other.insert(line("west", 10, 99, None, None)).await?;
    other.commit().await?;

    let mut tx = app.transaction().await?;
    let lines = Line::query();
    assert!(matches!(
        lines.project(net()).page(&mut tx, 1, 1).await,
        Err(Error::Forbidden)
    ));
    tx.scope(event)?;
    tx.insert_many(vec![
        line("east", 3, 4, Some(2), Some("17")),
        line("east", 2, 5, None, Some("007")),
        line("west", 1, 3, Some(0), None),
        line("west", 5, 3, None, Some("-5")),
    ])
    .await?;

    let entitled = net().gt(9) & (Line::DISCOUNT.is_null() | Line::PRICE.lt(4));
    let tier = ValueExpr::when(
        entitled.clone(),
        ValueExpr::literal("sale".to_owned()),
        Line::AISLE.expr(),
    );
    let result = lines
        .project((Line::AISLE, net(), tier, Line::DISCOUNT.expr().gt(0).expr()))
        .order_by_expr(net().desc())
        .page(&mut tx, 1, 4)
        .await?;
    assert!(!result.has_next);
    assert_eq!(
        result.items,
        [
            ("west".into(), 15, "sale".into(), None),
            ("east".into(), 10, "east".into(), Some(true)),
            ("east".into(), 10, "sale".into(), None),
            ("west".into(), 3, "west".into(), Some(false)),
        ]
    );
    let top = lines
        .project((Line::AISLE, net()))
        .distinct()
        .order_by_expr(net().desc())
        .limit(2);
    let first = top.page(&mut tx, 1, 1).await?;
    let second = top.page(&mut tx, 2, 1).await?;
    assert_eq!(first.items, [("west".into(), 15)]);
    assert_eq!(second.items, [("east".into(), 10)]);
    assert!(first.has_next && !second.has_next);
    assert!(top.page(&mut tx, 3, 1).await?.items.is_empty());
    assert_eq!(
        lines
            .project((Line::AISLE, net()))
            .distinct()
            .page(&mut tx, 1, 10)
            .await?
            .items,
        [("east".into(), 10), ("west".into(), 3), ("west".into(), 15)]
    );
    let clean = Line::DISCOUNT.expr().null_if(0).named("rebate");
    assert_eq!(
        lines
            .project(clean.clone())
            .order_by_expr(clean.desc())
            .distinct()
            .page(&mut tx, 1, 10)
            .await?
            .items,
        [Some(2), None]
    );
    assert_eq!(tx.count(&lines.refine(clean.is_null())).await?, 3);
    let parsed = Line::CAPTION.expr().try_integer();
    let numeric = parsed.clone().or_else(Line::DISCOUNT).coalesce(-1);
    assert_eq!(
        lines
            .project((numeric, parsed.as_text()))
            .page(&mut tx, 1, 4)
            .await?
            .items,
        [
            (17, Some("17".into())),
            (-1, None),
            (0, None),
            (-5, Some("-5".into()))
        ]
    );
    // A NULL column comparison is unknown, even after NOT.
    let eq = Line::DISCOUNT
        .expr()
        .compare_expr(Compare::Eq, Line::DISCOUNT);
    assert_eq!(tx.count(&lines.refine(!eq)).await?, 0);
    let nonzero = lines.refine(net().compare_expr(Compare::Gt, Line::PRICE));
    assert_eq!(tx.count(&nonzero).await?, 3);
    let parent = Event::query().filter_expr(nonzero.related(Line::EVENT)?);
    assert_eq!(tx.keys(&parent).await?, [event]);
    assert_eq!(
        tx.update_where(
            &lines.refine(entitled),
            vec![Line::CAPTION.set_expr(net().as_text().null_if(String::new()))]
        )
        .await?,
        2
    );
    assert_eq!(
        lines
            .project(Line::CAPTION)
            .page(&mut tx, 1, 4)
            .await?
            .items,
        [
            Some("17".into()),
            Some("10".into()),
            None,
            Some("15".into())
        ]
    );
    guards(&mut tx).await?;
    conversions(&mut tx).await?;
    integer_rates(&mut tx).await?;
    tx.rollback().await?;
    overflow(app).await
}

async fn guards(tx: &mut Transaction) -> Result<()> {
    let q = Line::query();
    for bad in ["", "units", "Discount", "sum)", "x;"] {
        assert!(matches!(
            q.project(net().named(bad)).page(tx, 1, 1).await,
            Err(Error::Invalid(_))
        ));
    }
    assert!(matches!(
        q.project((net(), net().named("NET"))).page(tx, 1, 1).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        q.project(Line::AISLE)
            .order_by_expr(net().asc())
            .page(tx, 1, 1)
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        Line::query()
            .order_by_expr(Line::ID.asc())
            .project(Line::AISLE)
            .distinct()
            .page(tx, 1, 1)
            .await,
        Err(Error::Invalid(_))
    ));
    let forged = Column::<Line, i64>::__new(Line::AISLE.field());
    assert!(matches!(
        q.project(forged.expr() + 1).page(tx, 1, 1).await,
        Err(Error::Invalid(_))
    ));
    let private = ValueExpr::when(Line::COST.gt(0), net(), Line::UNITS.expr());
    assert!(matches!(
        q.project(private).page(tx, 1, 1).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.count(&q.refine((Line::COST.expr() + 1).gt(2))).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.update_where(
            &q,
            vec![
                Line::UNITS.set(1),
                Line::PRICE.set_expr(ValueExpr::when(
                    net().gt(0),
                    ValueExpr::literal(0),
                    Line::PRICE.expr()
                ))
            ]
        )
        .await,
        Err(Error::Invalid(_))
    ));
    let related = Line::query().related(Line::EVENT)?;
    assert!(matches!(
        Event::query().project(related.expr()).page(tx, 1, 1).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

async fn conversions(tx: &mut Transaction) -> Result<()> {
    let cases = [
        ("0", Some(0)),
        ("-1", Some(-1)),
        ("9223372036854775807", Some(i64::MAX)),
        ("-9223372036854775808", Some(i64::MIN)),
        ("9223372036854775808", None),
        ("-9223372036854775809", None),
        ("-0", None),
        ("01", None),
        ("1.0", None),
        ("1\n", None),
        ("+3", None),
        (" 3", None),
        ("three", None),
        ("", None),
    ];
    tx.insert_many(
        cases
            .iter()
            .map(|(s, _)| line("parse", 1, 1, None, Some(s)))
            .collect::<Vec<_>>(),
    )
    .await?;
    let parse = Line::query().filter_expr(Line::AISLE.eq("parse"));
    let value = Line::CAPTION.expr().try_integer();
    assert_eq!(
        parse.project(value.clone()).page(tx, 1, 20).await?.items,
        cases.map(|v| v.1)
    );
    assert_eq!(tx.count(&parse.refine(value.is_not_null())).await?, 4);
    Ok(())
}

async fn integer_rates(tx: &mut Transaction) -> Result<()> {
    let cases = [
        (-7, Some(3), Some(-2), Some(-1)),
        (7, Some(-3), Some(-2), Some(1)),
        (-7, Some(-3), Some(2), Some(-1)),
        (7, Some(0), None, None),
        (7, None, None, None),
        (i64::MIN, Some(1), Some(i64::MIN), Some(0)),
        (i64::MIN, Some(3), Some(i64::MIN / 3), Some(-2)),
        (i64::MAX, Some(3), Some(i64::MAX / 3), Some(1)),
    ];
    tx.insert_many(
        cases
            .iter()
            .map(|&(price, divisor, _, _)| line("rate", 3, price, divisor, None))
            .collect::<Vec<_>>(),
    )
    .await?;
    let rows = Line::query().filter_expr(Line::AISLE.eq("rate"));
    let dividend = Line::PRICE.expr();
    let divisor = Line::DISCOUNT.expr().null_if(0);
    let rate = dividend
        .clone()
        .quotient(divisor.clone())
        .named("unit_rate");
    let remainder = dividend.clone().remainder(Line::DISCOUNT);
    // Both the required and the nullable operands participate in selected
    // arithmetic. Reconstructing MAX proves the division stayed integral.
    let calculated = rows
        .project((
            rate.clone(),
            remainder.clone(),
            rate.clone() * divisor.clone() + remainder.clone(),
            (dividend.clone() - remainder).quotient(Line::DISCOUNT),
        ))
        .page(tx, 1, 10)
        .await?;
    assert_eq!(
        calculated.items,
        cases.map(|(n, _, q, r)| (q, r, q.map(|_| n), q))
    );
    assert_eq!(
        tx.count(&rows.refine(divisor.remainder(Line::UNITS).is_null()))
            .await?,
        2
    );
    assert_eq!(tx.aggregate(&rows, rate.clone().count()).await?, 6);
    let best = rows
        .project(rate.clone())
        .order_by_expr(rate.desc())
        .limit(1)
        .page(tx, 1, 1)
        .await?;
    assert_eq!(best.items, [Some(i64::MAX / 3)]);
    assert_eq!(
        tx.update_where(
            &rows,
            vec![Line::DISCOUNT.set_expr(dividend.quotient(Line::DISCOUNT))]
        )
        .await?,
        cases.len() as u64
    );
    assert_eq!(
        rows.project(Line::DISCOUNT).page(tx, 1, 10).await?.items,
        cases.map(|(_, _, q, _)| q)
    );
    Ok(())
}

async fn overflow(app: &Application) -> Result<()> {
    let min = ValueExpr::<Price, i64>::literal(i64::MIN);
    for bad in [min.clone().quotient(-1), min.remainder(-1)] {
        let mut tx = app.snapshot().await?;
        let result = Price::query()
            .project(bad.coalesce(0))
            .page(&mut tx, 1, 1)
            .await;
        assert!(matches!(result, Err(Error::Constraint)), "{result:?}");
        tx.rollback().await?;
    }
    let mut tx = app.snapshot().await?;
    let query = Event::query().filter_expr(Event::USED.eq(11));
    let too_large = Event::USED.expr() + i64::MAX;
    // A cast cannot convert a promoted SQLite REAL into valid text.
    assert!(matches!(
        query
            .project(too_large.clone().as_text())
            .page(&mut tx, 1, 1)
            .await,
        Err(Error::Constraint)
    ));
    tx.rollback().await?;
    let mut tx = app.snapshot().await?;
    assert!(matches!(
        tx.count(&query.refine(too_large.lt(0))).await,
        Err(Error::Constraint)
    ));
    tx.rollback().await?;
    let mut tx = app.snapshot().await?;
    // Losing the low digit on a wide intermediate must not silently
    // change a predicate when the mathematical result returns to one.
    type Whole = Decimal<18, 0>;
    let large = Whole::from_scaled(999_999_999_999_999_999)?;
    let mut units = ValueExpr::<Price, Whole>::literal(Whole::from_scaled(1)?);
    for _ in 0..10 {
        units = units + large;
    }
    for _ in 0..10 {
        units = units - large;
    }
    let lost = Price::query().filter_expr(units.eq(Whole::from_scaled(0)?));
    assert!(matches!(tx.count(&lost).await, Err(Error::Constraint)));
    tx.rollback().await?;
    let mut tx = app.snapshot().await?;
    let cap: Decimal<12, 2> = "9999999999.99".parse()?;
    assert!(matches!(
        Price::query()
            .project(Price::USD.expr() + cap)
            .page(&mut tx, 1, 1)
            .await,
        Err(Error::Constraint)
    ));
    tx.rollback().await
}
