use super::*;
use Rounding::{Exact, HalfAwayFromZero, HalfEven};

type Amount = Decimal<18, 2>;

pub(super) async fn exercise(app: &Application, id: Key<Price>) -> Result<()> {
    let prices = Price::filter(|p| p.id.eq(id));
    let mut tx = app.transaction().await?;
    let invalid = ValueExpr::<Price, i64>::literal(1).as_decimal::<19, 19>();
    assert!(matches!(
        tx.preview_all(&prices.refine(invalid.floor().gt(0))),
        Err(Error::Invalid(_))
    ));
    let invalid_null = ValueExpr::<Price, Option<Decimal<1, 2>>>::literal(None);
    assert!(matches!(
        tx.preview_all(&prices.refine(invalid_null.abs().is_null())),
        Err(Error::Invalid(_))
    ));
    let p = Price::cols();
    let stored = p.usd.expr();
    let rows = prices
        .project((
            stored.clone().as_integer(HalfEven),
            stored.clone().round(1, HalfEven),
            stored.clone().round(1, HalfAwayFromZero),
            stored.clone().as_integer(HalfEven).as_decimal::<12, 2>(),
        ))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(
        rows.items,
        [(19, "19.00".parse()?, "19.10".parse()?, "19.00".parse()?)]
    );
    let mut updated = tx.one(&prices).await?;
    updated = tx
        .update(
            &prices,
            id,
            Some(updated.version),
            vec![p.usd.set_expr(stored.clone().round(1, HalfEven))],
        )
        .await?;
    assert_eq!(updated.usd.to_string(), "19.00");
    assert_eq!(
        tx.count(&prices.refine(stored.as_integer(Exact).eq(19)))
            .await?,
        1
    );

    for (decimal, nearest, away, floor, ceil) in [
        ("-2.50", -2, -3, -3, -2),
        ("-3.50", -4, -4, -4, -3),
        ("2.50", 2, 3, 2, 3),
        ("-0.01", 0, 0, -1, 0),
        (
            "9007199254740992.51",
            9007199254740993,
            9007199254740993,
            9007199254740992,
            9007199254740993,
        ),
    ] {
        let value = ValueExpr::<Price, Amount>::literal(decimal.parse()?);
        let rows = prices
            .project((
                value.clone().as_integer(HalfEven),
                value.clone().as_integer(HalfAwayFromZero),
                value.clone().floor(),
                value.ceil(),
            ))
            .page(&mut tx, 1, 1)
            .await?;
        assert_eq!(rows.items, [(nearest, away, floor, ceil)], "{decimal}");
    }
    let missing = ValueExpr::<Price, Option<i64>>::literal(None);
    let rows = prices
        .project((
            missing
                .as_decimal::<12, 2>()
                .round(0, HalfEven)
                .abs()
                .ceil(),
            ValueExpr::literal(-4_i64).abs(),
            ValueExpr::<Price, Amount>::literal("-3.14".parse()?).abs(),
        ))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(rows.items, [(None, 4, "3.14".parse()?)]);
    tx.rollback().await?;

    // Execution failures must remain visible inside a predicate as well.
    for predicate in [
        p.usd.as_integer(Exact).eq(19),
        ValueExpr::literal(100_i64)
            .as_decimal::<4, 2>()
            .gt("0".parse::<Decimal<4, 2>>()?),
        ValueExpr::<Price, Amount>::literal("9999999999999999.99".parse()?)
            .round(0, HalfEven)
            .gt("0".parse::<Amount>()?),
        ValueExpr::literal(i64::MIN).abs().gt(0),
    ] {
        let mut tx = app.transaction().await?;
        let result = tx.count(&prices.refine(predicate)).await;
        assert!(matches!(result, Err(Error::Constraint)), "{result:?}");
        tx.rollback().await?;
    }
    Ok(())
}
