use nuages::prelude::*;

#[derive(Model)]
#[model(name = "compare.Session", table = "cmp_session")]
struct Session {
    id: Key<Self>,
    topic: String,
    caption: Option<String>,
    #[column(min = 0)]
    remaining: i64,
    capacity: i64,
    price: Decimal<8, 2>,
    starts: Date,
    rating: Option<i64>,
}

pub(super) fn register(app: App) -> App {
    app.model::<Session>()
}

pub(super) async fn exercise(app: &Application, _: &std::path::Path) -> Result<()> {
    let mut tx = app.transaction().await?;
    let a: Date = "2028-02-29".parse()?;
    let b: Date = "2028-03-01".parse()?;
    for (topic, remaining, rating, price, day) in [
        ("Café Jazz_50% '한글'", 0, None, "0.01", a),
        ("연주 ABCdefghijklmnopqrstuvwxyz", 3, Some(0), "9.90", a),
        ("Noon Café", 5, Some(5), "10", b),
    ] {
        tx.insert(vec![
            Session::TOPIC.set(topic.into()),
            Session::CAPTION.set(rating.map(|_| topic.to_owned())),
            Session::REMAINING.set(remaining),
            Session::RATING.set(rating),
            Session::CAPACITY.set(5),
            Session::PRICE.set(price.parse()?),
            Session::STARTS.set(day),
        ])
        .await?;
    }
    let base = QuerySet::new(Session::REMAINING.gt(-1));
    assert_eq!(
        tx.count(
            &base
                .clone()
                .filter_expr(Filter::eq(Session::REMAINING.field(), "-1".into())?)
        )
        .await?,
        0
    );
    assert!(matches!(
        Session::assignment(Session::REMAINING.field(), "-1".into()),
        Err(Error::Invalid("remaining"))
    ));
    let topic = String::from("Noon Café");
    let literal =
        Session::filter(|s| s.topic.eq(&topic) & s.caption.eq("Noon Café") & s.rating.eq(5));
    drop(topic);
    assert_eq!(tx.one(&literal).await?.remaining, 5);
    let missing = Session::filter(|s| s.caption.eq(None) & s.rating.expr().eq(None));
    assert_eq!(tx.one(&missing).await?.remaining, 0);
    let bounded = Session::filter(|s| {
        s.caption.between("Noon", "Noon Z") & s.caption.expr().ne("Noon") & s.rating.expr().eq(5)
    });
    assert_eq!(tx.one(&bounded).await?.remaining, 5);
    let open = base
        .clone()
        .filter_expr(Session::REMAINING.between(1, 5))
        .filter_expr(Session::REMAINING.compare_column(Compare::Lt, Session::CAPACITY));
    assert_eq!(tx.one(&open).await?.remaining, 3);
    // Ratings are NULL, zero and five. SQL NOT preserves unknown, whereas
    // excluding a match keeps a row with a missing rating.
    let five = Session::RATING.eq(Some(5));
    assert_eq!(tx.count(&base.clone().filter_expr(!five.clone())).await?, 1);
    assert_eq!(tx.count(&base.clone().exclude_expr(five.clone())).await?, 2);
    assert_eq!(tx.count(&Session::exclude(|s| s.rating.gt(0))).await?, 2);
    assert_eq!(
        tx.count(&Session::exclude(|s| s.rating.is_null())).await?,
        2
    );
    let scoped = Session::filter(|s| s.remaining.gt(0));
    assert_eq!(
        tx.one(&scoped.exclude(|s| s.rating.gt(0))).await?.remaining,
        3
    );
    let combined = base
        .clone()
        .exclude_expr(five.clone() | Session::REMAINING.eq(0));
    assert_eq!(tx.one(&combined).await?.remaining, 3);
    assert_eq!(
        tx.count(&base.clone().exclude_expr(five & Session::REMAINING.eq(0)))
            .await?,
        3
    );
    assert_eq!(
        tx.count(&base.clone().exclude_expr(Filter::all())).await?,
        0
    );
    assert_eq!(
        tx.count(&base.clone().exclude_expr(Filter::none())).await?,
        3
    );
    let range = Session::STARTS
        .gte(a)
        .and(Session::STARTS.lt(b))
        .and(Session::PRICE.lte("9.90".parse::<Decimal<8, 2>>()?))
        .and(Session::RATING.is_null().or(Session::RATING.gt(3)));
    assert_eq!(tx.one(&base.clone().filter_expr(range)).await?.remaining, 0);
    assert_eq!(
        tx.count(
            &base
                .clone()
                .filter_expr(Session::RATING.is_not_null().and(!Session::RATING.gt(0)))
        )
        .await?,
        1
    );
    assert_eq!(
        tx.count(&base.clone().filter_expr(Session::REMAINING.between(4, 1)))
            .await?,
        0
    );
    for (needle, n) in [
        ("jAZZ_50% '한글'", 1),
        ("%", 1),
        ("cAfÉ", 0),
        ("CAFé", 2),
        ("ABCDeFGHIJKLMNOPQRSTUVWXYZ", 1),
        ("%' or 1=1--", 0),
        ("", 3),
    ] {
        assert_eq!(
            tx.count(&base.clone().filter_expr(Session::TOPIC.icontains(needle)))
                .await?,
            n
        );
    }
    assert_eq!(
        tx.count(&base.clone().filter_expr(Session::CAPTION.icontains("noon")))
            .await?,
        1
    );
    assert_eq!(
        tx.count(&base.clone().filter_expr(Session::CAPTION.contains("noon")))
            .await?,
        0
    );
    assert!(matches!(
        tx.count(&base.filter_expr(Session::TOPIC.icontains("\0")))
            .await,
        Err(Error::Invalid(_))
    ));
    tx.rollback().await
}
