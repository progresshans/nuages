//! The public report path runs against all three database adapters.
use super::{Event, Pending, Talk, Usd};
use nuages::prelude::*;

pub(super) async fn exercise(
    tx: &mut Transaction,
    visible: &Query<Talk>,
    events: &Query<Event>,
    jazz: UuidKey<Event>,
    blues: UuidKey<Event>,
) -> Result<()> {
    computed(tx, visible, events, jazz).await?;
    computed_keys(tx, visible, jazz, blues).await?;
    let rated = Talk::RATING.is_not_null();
    let high = Talk::PRICE.sum().filter(Talk::RATING.gte(5)).named("high");
    let (sum, mean, distinct, prices, empty, count) = tx
        .aggregate(
            visible,
            (
                high.clone(),
                Talk::RATING.avg().distinct(),
                Talk::PRICE.sum().distinct(),
                Talk::PRICE.avg(),
                Talk::RATING.avg().filter(Talk::VISIBLE.eq(false)),
                Talk::ID.count().filter(rated).filter(Talk::RATING.lt(5)),
            ),
        )
        .await?;
    assert_eq!(sum, Some("39.98".parse()?));
    assert_eq!(distinct, Some("30.00".parse()?));
    assert_eq!((empty, count), (None, 1));
    let mean = mean.unwrap();
    assert_eq!((mean.sum_units(), mean.count(), mean.scale()), (9, 2, 0));
    assert!(mean.integer(Rounding::Exact).is_err());
    assert_eq!(mean.integer(Rounding::HalfEven)?, 4);
    assert_eq!(mean.integer(Rounding::HalfAwayFromZero)?, 5);
    let prices = prices.unwrap();
    assert_eq!(
        prices.decimal::<8, 4>(Rounding::Exact)?.to_string(),
        "12.4975"
    );
    assert_eq!(
        prices.decimal::<8, 2>(Rounding::HalfEven)?.to_string(),
        "12.50"
    );
    assert!(prices.decimal::<3, 2>(Rounding::HalfEven).is_err());

    // Equal prices contribute to the sum twice. NULL keys form a distinct
    // group and a nonmatching metric filter must preserve the parent group.
    let total = Talk::PRICE.sum().named("revenue");
    let threshold = Usd::from_scaled(2)?;
    let groups = || {
        visible
            .group_by((Talk::EVENT, Talk::RATING))
            .having(high.is_not_null().or(total.gt(threshold)))
            .having(!Talk::ID.count().lt(1))
            .order_by(total.desc())
    };
    let metrics = (total, high.clone());
    let rows = tx.grouped(groups(), metrics.clone()).await?;
    assert_eq!(
        rows,
        [
            (
                (UuidRef::new(jazz), Some(5)),
                (Some("39.98".parse()?), Some("39.98".parse()?))
            ),
            ((UuidRef::new(blues), None), (Some("9.99".parse()?), None)),
        ]
    );
    let top = groups().top_per(Talk::EVENT, 1);
    let preview = tx.preview_grouped(&top, &metrics)?;
    assert!(preview.sql.contains("ROW_NUMBER() OVER") && preview.sql.contains("HAVING"));
    assert!(preview.bind_count > 4 && !preview.sql.contains("39.98"));
    let mut winners = tx.grouped(top, metrics.clone()).await?;
    winners.sort_by_key(|((_, rating), _)| std::cmp::Reverse(*rating));
    assert_eq!(winners, rows);

    let amounts = || {
        visible
            .group_by((Talk::EVENT, Talk::RATING))
            .order_by(total.desc())
            .limit(2)
    };
    let plan = tx.preview_grouped(&amounts(), &total)?;
    assert!(plan.sql.contains(" LIMIT "));
    let first = tx.grouped_page(amounts(), total, 1, 1).await?;
    let second = tx.grouped_page(amounts(), total, 2, 1).await?;
    assert!(first.has_next && !second.has_next);
    assert_eq!(first.items, [(rows[0].0, rows[0].1.0)]);
    assert_eq!(second.items, [(rows[1].0, rows[1].1.0)]);
    assert!(
        tx.grouped_page(amounts(), total, 3, 1)
            .await?
            .items
            .is_empty()
    );
    assert!(matches!(
        tx.grouped_page(amounts(), total, 0, 1).await,
        Err(Error::Invalid(_))
    ));
    let per_event = tx
        .grouped(
            visible
                .group_by((Talk::EVENT, Talk::RATING))
                .order_by(total.desc())
                .top_per(Talk::EVENT, 1),
            total,
        )
        .await?;
    assert_eq!(per_event.len(), 2);
    assert!(!per_event.iter().any(|((_, rating), _)| *rating == Some(4)));

    let filtered = Talk::PRICE.avg().filter(Talk::RATING.gte(5));
    let page = tx
        .annotate_page(
            events.project(Event::ID),
            visible.related_measure(Talk::EVENT, filtered),
            1,
            5,
        )
        .await?;
    assert_eq!(page.items.len(), 3);
    for (id, value) in page.items {
        assert_eq!(
            value
                .map(|m| m.decimal::<12, 2>(Rounding::Exact))
                .transpose()?,
            (id == jazz).then_some("19.99".parse()?)
        );
    }

    let hidden = Talk::ID.count().filter(Talk::COST.gt(0));
    assert!(matches!(
        tx.aggregate(visible, hidden.clone()).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.grouped(visible.group_by(Talk::EVENT).having(hidden.gt(0)), total)
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.grouped(
            visible
                .group_by(Talk::EVENT)
                .order_by(Talk::COST.sum().desc())
                .limit(0),
            total
        )
        .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.grouped(visible.group_by(Talk::EVENT).top_per(Talk::TITLE, 1), total)
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.aggregate(
            events,
            Event::ID
                .count()
                .filter(Filter::related(Pending::EVENT, Filter::all()))
        )
        .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.aggregate(visible, Talk::ID.count().named("bad alias"))
            .await,
        Err(Error::Invalid(_))
    ));
    Ok(())
}

async fn computed(
    tx: &mut Transaction,
    visible: &Query<Talk>,
    events: &Query<Event>,
    jazz: UuidKey<Event>,
) -> Result<()> {
    let score = Talk::RATING.expr().coalesce(0) + 1;
    let adjusted = Talk::PRICE.expr() + Usd::from_scaled(1)?;
    let (sum, mean, unique) = tx
        .aggregate(
            visible,
            (
                adjusted.clone().sum(),
                adjusted.avg(),
                score.clone().count_distinct(),
            ),
        )
        .await?;
    assert_eq!(sum, Some("50.03".parse()?));
    assert_eq!(
        mean.unwrap().decimal::<8, 4>(Rounding::Exact)?.to_string(),
        "12.5075"
    );
    assert_eq!(unique, 3);

    // The same expression occurs at the child level and as a grouped
    // projection, predicate, HAVING condition and numeric ORDER BY term.
    let points = score.clone().named("points").sum().filter(score.gt(1));
    let groups = visible
        .group_by(Talk::EVENT)
        .having(points.gte(17))
        .order_by(points.desc());
    assert_eq!(
        tx.grouped(groups, points.clone()).await?,
        [(UuidRef::new(jazz), Some(17))]
    );
    let page = tx
        .annotate_page(
            events.project(Event::ID),
            visible.related_measure(Talk::EVENT, points.clone()),
            1,
            5,
        )
        .await?;
    assert_eq!(page.items.len(), 3);
    for (id, value) in page.items {
        assert_eq!(value, (id == jazz).then_some(17));
    }
    assert!(matches!(
        tx.aggregate(visible, (points, Talk::ID.count().named("POINTS")))
            .await,
        Err(Error::Invalid(_))
    ));
    let hidden = ValueExpr::when(Filter::none(), Talk::COST.expr(), ValueExpr::literal(0));
    assert!(matches!(
        tx.aggregate(visible, hidden.sum()).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

async fn computed_keys(
    tx: &mut Transaction,
    visible: &Query<Talk>,
    jazz: UuidKey<Event>,
    blues: UuidKey<Event>,
) -> Result<()> {
    let n = Talk::ID.count();
    let score = Talk::RATING.expr().coalesce(0).named("score");
    let groups = visible.group_by(score.clone()).order_by(score.desc());
    let direct = tx.preview_grouped(&visible.group_by(Talk::RATING), &n)?;
    let preview = tx.preview_grouped(&groups, &n)?;
    // One fallback parameter for SELECT, GROUP BY and both order terms.
    assert_eq!(preview.bind_count, direct.bind_count + 1);
    assert!(!preview.sql.contains("cost"));
    assert_eq!(tx.grouped(groups, n).await?, [(5, 2), (4, 1), (0, 1)]);

    // A tie in the aggregate order crosses a page boundary. NULL keys
    // sort last, with one group for both a NULL and the removed rating.
    let tied = || {
        visible
            .group_by(Talk::RATING.expr().null_if(4))
            .order_by(n.desc())
    };
    let first = tx.grouped_page(tied(), n, 1, 1).await?;
    let second = tx.grouped_page(tied(), n, 2, 1).await?;
    assert!(first.has_next && !second.has_next);
    assert_eq!(first.items, [(Some(5), 2)]);
    assert_eq!(second.items, [(None, 2)]);

    let band = ValueExpr::when(
        Talk::RATING.gte(5),
        ValueExpr::literal("premium".to_owned()),
        ValueExpr::literal("standard".to_owned()),
    )
    .named("band");
    let groups = visible
        .group_by((Talk::EVENT, band.clone()))
        .having(n.gte(1))
        .order_by(band.desc())
        .order_by((n.desc(), band.asc()))
        .top_per(Talk::EVENT, 1);
    let preview = tx.preview_grouped(&groups, &n)?;
    assert!(!preview.sql.contains("premium") && !preview.sql.contains("standard"));
    assert_eq!(preview.bind_count, direct.bind_count + 5);
    let mut top = tx.grouped(groups, n).await?;
    top.sort_by_key(|(_, count)| *count);
    assert_eq!(
        top,
        [
            ((UuidRef::new(blues), "standard".to_owned()), 1),
            ((UuidRef::new(jazz), "premium".to_owned()), 2),
        ]
    );

    // Inputs needed only by HAVING, ordering and a conditional result
    // survive the inner projection without leaking into the output tuple.
    let total = (Talk::PRICE.expr() + Usd::from_scaled(1)?).sum();
    let groups = visible
        .group_by((Talk::EVENT, score.clone()))
        .having(total.gt(Usd::from_scaled(3)?))
        .order_by(Talk::TITLE.min().asc())
        .then_by(Talk::EVENT.desc());
    let selected = n.filter(Talk::RATING.is_not_null());
    assert_eq!(
        tx.grouped(groups, selected).await?,
        [((UuidRef::new(blues), 0), 0), ((UuidRef::new(jazz), 5), 2),]
    );

    let hidden = ValueExpr::when(Filter::none(), Talk::COST.expr(), ValueExpr::literal(0));
    assert!(matches!(
        tx.grouped(visible.group_by(hidden).limit(0), n).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.grouped(visible.group_by(score.clone()), n.named("SCORE"))
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.grouped(visible.group_by((score.clone(), band.named("SCORE"))), n)
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.grouped(visible.group_by(score.clone().named("title")), n)
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.grouped(visible.group_by(Talk::EVENT).order_by(score.asc()), n)
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.grouped(visible.group_by(score).order_by(Talk::EVENT.asc()), n)
            .await,
        Err(Error::Invalid(_))
    ));
    Ok(())
}
