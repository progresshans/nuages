//! The public report path runs against all three database adapters.
use super::{Attendance, Event, Pending, Talk, Team, Usd};
use nuages::{data::assert_queries, prelude::*};

pub(super) async fn current(app: &Application, team: Key<Team>) -> Result<()> {
    let talks = Talk::filter(|t| t.visible).order_by(|t| t.title.asc());
    let t = Talk::cols();
    let metrics = || {
        (
            t.id.count(),
            t.price.sum().filter(t.rating.gte(5)),
            t.rating.count(),
        )
    };
    // A model selector never supplies the missing organization itself.
    assert!(matches!(
        assert_queries(0, app.scope(talks.aggregate(|t| t.id.count()))).await,
        Err(Error::Forbidden)
    ));
    let mut tx = app.snapshot().await?;
    tx.scope(team)?;
    let totals = tx.aggregate(&talks, metrics()).await?;
    let groups = tx
        .grouped(talks.clone().group_by_expr(t.rating), metrics())
        .await?;
    let columns = || (t.title, t.rating, t.title.length().named("letters"));
    let expected = talks.project(columns()).page(&mut tx, 1, 2).await?;
    assert_eq!(totals, (4, Some("39.98".parse()?), 3));
    assert_eq!(
        groups,
        [
            (Some(4), (1, None, 1)),
            (Some(5), (2, Some("39.98".parse()?), 2)),
            (None, (1, None, 0)),
        ]
    );
    tx.run(async {
        independent_metrics().await?;
        let calls = std::cell::Cell::new(0);
        let total = talks.aggregate(|t| {
            calls.set(calls.get() + 1);
            (
                t.id.count(),
                t.price.sum().filter(t.rating.gte(5)),
                t.rating.count(),
            )
        });
        assert_eq!(calls.get(), 1);
        assert_eq!(assert_queries(1, total).await?, totals);
        assert_eq!(calls.get(), 1);
        assert_eq!(
            assert_queries(1, talks.aggregate_expr(metrics())).await?,
            totals
        );
        let selectors = std::cell::Cell::new(0);
        let by_rating = assert_queries(0, async {
            Talk::filter(|t| t.visible)
                .group_by(|t| {
                    selectors.set(selectors.get() + 1);
                    t.rating
                })
                .annotate(|t| {
                    selectors.set(selectors.get() + 1);
                    (
                        t.id.count(),
                        t.price.sum().filter(t.rating.gte(5)),
                        t.rating.count(),
                    )
                })
        })
        .await;
        assert_eq!(selectors.get(), 2);
        assert_eq!(assert_queries(1, by_rating.all()).await?, groups);
        let first = by_rating.page((1, 2)).await?;
        let last = by_rating.page((2, 2)).await?;
        assert_eq!(selectors.get(), 2);
        assert_eq!(first.items, groups[..2]);
        assert_eq!(last.items, groups[2..]);
        assert!(first.has_next && !last.has_next);
        // Storage projections support expressions as well as simple columns.
        let values = talks
            .clone()
            .values(|t| (t.title, t.rating, t.title.length().named("letters")));
        assert_eq!(assert_queries(1, values.page((1, 2))).await?, expected);
        assert_eq!(
            talks.clone().values_expr(columns()).page((1, 2)).await?,
            expected
        );
        let computed = talks
            .clone()
            .group_by(|t| t.rating.expr().coalesce(0))
            .annotate(|t| t.id.count())
            .all()
            .await?;
        assert_eq!(computed, [(0, 1), (4, 1), (5, 2)]);
        let empty = talks
            .refine(Filter::none())
            .aggregate(|t| (t.id.count(), t.rating.sum()))
            .await?;
        assert_eq!(empty, (0, None));
        assert_queries(0, async {
            assert!(matches!(
                talks.aggregate(|t| t.id.count().filter(t.cost.gt(0))).await,
                Err(Error::Forbidden)
            ));
            assert!(matches!(
                talks
                    .clone()
                    .group_by(|t| t.cost)
                    .annotate(|t| t.id.count())
                    .all()
                    .await,
                Err(Error::Forbidden)
            ));
            assert!(matches!(
                talks.clone().values(|t| t.cost).page((1, 2)).await,
                Err(Error::Forbidden)
            ));
            assert!(matches!(
                talks.clone().values(|t| t.title).page((0, 1)).await,
                Err(Error::Invalid("page"))
            ));
            assert!(matches!(
                talks
                    .group_by(|t| t.rating)
                    .annotate(|t| t.id.count())
                    .page((1, 0))
                    .await,
                Err(Error::Invalid("page"))
            ));
        })
        .await;
        Ok(())
    })
    .await
}

async fn independent_metrics() -> Result<()> {
    let events = Event::filter(|e| e.published)
        .annotate(|e| {
            (
                e.attendance.id.count().filter(|a| a.checked_in),
                e.talks.price.sum().filter(|t| t.visible),
                e.talks.rating.avg().filter(|t| t.visible),
            )
        })
        .order_by(|e| e.title.asc());
    let rows = assert_queries(1, events.all()).await?;
    let values = rows
        .into_iter()
        .map(|(event, (checked, sum, rating))| {
            (
                event.title,
                checked,
                sum,
                rating.map(|avg| (avg.sum_units(), avg.count())),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        values,
        [
            ("Blues".into(), 0, Some("9.99".parse()?), None),
            ("Festival".into(), 2, Some("40.00".parse()?), Some((14, 3))),
            ("Later".into(), 0, None, None),
        ]
    );
    let unregistered = Event::query().annotate(|e| e.pending.count());
    assert!(matches!(
        assert_queries(0, unregistered.all()).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

pub(super) async fn exercise(
    tx: &mut Transaction,
    visible: &QuerySet<Talk>,
    events: &QuerySet<Event>,
    jazz: UuidKey<Event>,
    blues: UuidKey<Event>,
) -> Result<()> {
    computed(tx, visible, events, jazz).await?;
    computed_keys(tx, visible, jazz, blues).await?;
    // Filter each collection independently. Repeated amounts still count
    // twice, and both an all-NULL rating and an empty relation keep the parent.
    let visits = Attendance::query();
    let annotated = assert_queries(
        1,
        tx.annotate_page(
            events.project(Event::TITLE),
            (
                visits.related_measure(
                    Attendance::EVENT,
                    Attendance::ID
                        .count()
                        .filter(Attendance::CHECKED_IN.eq(true)),
                ),
                visible.related_measure(Talk::EVENT, Talk::PRICE.sum().filter(Talk::RATING.gte(5))),
            ),
            1,
            3,
        ),
    )
    .await?;
    assert_eq!(
        annotated.items,
        [
            ("Blues".to_owned(), (0, None)),
            ("Festival".to_owned(), (2, Some("39.98".parse()?))),
            ("Later".to_owned(), (0, None)),
        ]
    );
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
            .clone()
            .group_by(|t| (t.event, t.rating))
            .having(high.is_not_null().or(total.gt(threshold)))
            .having(!Talk::ID.count().lt(1))
            .order_by_expr(total.desc())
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
    let top = groups().top_per(|t| t.event, 1);
    let preview = tx.preview_grouped(&top, &metrics)?;
    assert!(preview.sql.contains("ROW_NUMBER() OVER") && preview.sql.contains("HAVING"));
    assert!(preview.bind_count > 4 && !preview.sql.contains("39.98"));
    let mut winners = tx.grouped(top, metrics.clone()).await?;
    winners.sort_by_key(|((_, rating), _)| std::cmp::Reverse(*rating));
    assert_eq!(winners, rows);

    let amounts = || {
        visible
            .clone()
            .group_by(|t| (t.event, t.rating))
            .order_by_expr(total.desc())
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
                .clone()
                .group_by(|t| (t.event, t.rating))
                .order_by_expr(total.desc())
                .top_per(|t| t.event, 1),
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
        tx.grouped(
            visible.clone().group_by(|t| t.event).having(hidden.gt(0)),
            total
        )
        .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.grouped(
            visible
                .clone()
                .group_by(|t| t.event)
                .order_by_expr(Talk::COST.sum().desc())
                .limit(0),
            total
        )
        .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.grouped(
            visible
                .clone()
                .group_by(|t| t.event)
                .top_per_expr(Talk::TITLE, 1),
            total
        )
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
    visible: &QuerySet<Talk>,
    events: &QuerySet<Event>,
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
        .clone()
        .group_by(|t| t.event)
        .having(points.gte(17))
        .order_by_expr(points.desc());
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
    visible: &QuerySet<Talk>,
    jazz: UuidKey<Event>,
    blues: UuidKey<Event>,
) -> Result<()> {
    let n = Talk::ID.count();
    let score = Talk::RATING.expr().coalesce(0).named("score");
    let groups = visible
        .clone()
        .group_by_expr(score.clone())
        .order_by_expr(score.desc());
    let direct = tx.preview_grouped(&visible.clone().group_by_expr(Talk::RATING), &n)?;
    let preview = tx.preview_grouped(&groups, &n)?;
    // One fallback parameter for SELECT, GROUP BY and both order terms.
    assert_eq!(preview.bind_count, direct.bind_count + 1);
    assert!(!preview.sql.contains("cost"));
    assert_eq!(tx.grouped(groups, n).await?, [(5, 2), (4, 1), (0, 1)]);

    // A tie in the aggregate order crosses a page boundary. NULL keys
    // sort last, with one group for both a NULL and the removed rating.
    let tied = || {
        visible
            .clone()
            .group_by_expr(Talk::RATING.expr().null_if(4))
            .order_by_expr(n.desc())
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
        .clone()
        .group_by(|t| (t.event, band.clone()))
        .having(n.gte(1))
        .order_by_expr(band.desc())
        .order_by_expr((n.desc(), band.asc()))
        .top_per(|t| t.event, 1);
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
        .clone()
        .group_by(|t| (t.event, score.clone()))
        .having(total.gt(Usd::from_scaled(3)?))
        .order_by_expr((Talk::TITLE.min().asc(), Talk::EVENT.desc()));
    let selected = n.filter(Talk::RATING.is_not_null());
    assert_eq!(
        tx.grouped(groups, selected).await?,
        [((UuidRef::new(blues), 0), 0), ((UuidRef::new(jazz), 5), 2),]
    );

    let hidden = ValueExpr::when(Filter::none(), Talk::COST.expr(), ValueExpr::literal(0));
    assert!(matches!(
        tx.grouped(visible.clone().group_by_expr(hidden).limit(0), n)
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.grouped(
            visible.clone().group_by_expr(score.clone()),
            n.named("SCORE")
        )
        .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.grouped(
            visible
                .clone()
                .group_by_expr((score.clone(), band.named("SCORE"))),
            n
        )
        .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.grouped(
            visible.clone().group_by_expr(score.clone().named("title")),
            n
        )
        .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.grouped(
            visible
                .clone()
                .group_by(|t| t.event)
                .order_by_expr(score.asc()),
            n
        )
        .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.grouped(
            visible
                .clone()
                .group_by_expr(score)
                .order_by_expr(Talk::EVENT.asc()),
            n
        )
        .await,
        Err(Error::Invalid(_))
    ));
    Ok(())
}
