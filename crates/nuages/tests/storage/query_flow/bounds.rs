//! Read the same standings before and after mounting a public collection.
//! Only the bib is returned. Both sort columns and the key are absent.
use nuages::{
    data::{assert_queries, measure_queries},
    prelude::*,
};

#[derive(Model)]
#[model(name = "race.Score", table = "race_score")]
#[schema(fields(id, bib, team, points))]
struct Score {
    id: Key<Self>,
    bib: i64,
    team: String,
    points: Option<i64>,
    ranked: bool,
    published: bool,
}

impl Policy for Score {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::RANKED.eq(true)
    }
}

#[derive(FromQuery)]
#[from_query(Score)]
struct Runner {
    bib: i64,
}

const STANDINGS: ResourceHandle<Score> = ResourceHandle::new("race.standings");

pub(super) fn register(app: App, published: bool) -> App {
    if !published {
        return app.model::<Score>();
    }
    app.mount(
        STANDINGS
            .builder()
            .api("/standings/")
            .read_only()
            .narrow(|_| Score::PUBLISHED.eq(true))
            .order_by_expr(Score::BIB.asc())
            .page_size(2),
    )
}

fn ordered<Q: QueryScope<Score>>(source: Q, order: Order<Score>) -> Q {
    source
        .order_by(|s| s.id)
        .order_by_expr((order, Score::TEAM.asc()))
}

fn orders() -> [(Order<Score>, [i64; 6]); 2] {
    [
        (Score::POINTS.asc(), [12, 13, 16, 10, 14, 15]),
        (Score::POINTS.desc().nulls_first(), [10, 14, 15, 16, 12, 13]),
    ]
}

pub(super) async fn seed(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    // 13 precedes 12 in storage but follows it by team. 14 and 15 tie
    // on both terms across a NULL-first continuation. Neither hidden
    // entrant (17 or 18) matches the exclusion.
    for (bib, team, points) in [
        (10, "Blue", None),
        (11, "Green", Some(0)),
        (13, "Red", Some(5)),
        (12, "Blue", Some(5)),
        (14, "Red", None),
        (15, "Red", None),
        (16, "Green", Some(7)),
        (17, "Blue", Some(9)),
        (18, "Blue", None),
    ] {
        tx.insert(vec![
            Score::BIB.set(bib),
            Score::TEAM.set(team.into()),
            Score::POINTS.set(points),
            Score::RANKED.set(bib != 17),
            Score::PUBLISHED.set(bib != 18),
        ])
        .await?;
    }
    let base = Score::query()
        .filter_expr(Score::scope(None))
        .filter_expr(Score::PUBLISHED);
    let zero = Score::POINTS.eq(Some(0));
    let nonzero = ordered(base.clone().filter_expr(!zero.clone()), Score::POINTS.asc());
    assert_eq!(
        nonzero.project(Score::BIB).all(&mut tx).await?,
        [12, 13, 16]
    );
    let eligible = base.exclude_expr(zero);
    let key = CursorKey::generate()?;
    for (order, expected) in orders() {
        let rows = ordered(eligible.clone(), order);
        let bibs = rows.project(Score::BIB);
        assert_eq!(bibs.all(&mut tx).await?, expected);
        let mut after = None;
        for (i, pair) in expected.chunks(2).enumerate() {
            let page = bibs.cursor_page(&mut tx, &key, after.as_deref(), 2).await?;
            assert_eq!(page.items, pair);
            after = page.next;
            assert_eq!(after.is_some(), i < 2);
        }
    }
    let reset = eligible.order_by(|s| s.points).clear_ordering();
    assert_eq!(
        reset.project(Score::BIB).all(&mut tx).await?,
        [10, 13, 12, 14, 15, 16]
    );
    for (number, size) in [(0, 2), (1, 0), (u32::MAX, u32::MAX)] {
        assert!(matches!(
            assert_queries(0, tx.page(&reset, number, size)).await,
            Err(Error::Invalid("page"))
        ));
    }
    tx.commit().await
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let mut tx = app.snapshot().await?;
    let mut source = STANDINGS.read(&mut tx)?;
    let zero = Score::POINTS.eq(Some(0));
    let mut nonzero = ordered(source.refine(!zero.clone()), Score::POINTS.asc());
    assert_eq!(nonzero.project_page(Score::BIB, 1).await?.items, [12, 13]);
    assert_eq!(nonzero.project_page(Score::BIB, 2).await?.items, [16]);
    drop(nonzero);

    let mut eligible = source.select::<Runner>().exclude_expr(zero);
    let key = CursorKey::generate()?;
    for (order, expected) in orders() {
        let mut rows = ordered(eligible.refine(Filter::all()), order);
        let mut after = None;
        for (i, pair) in expected.chunks(2).enumerate() {
            let page = rows
                .cursor_page(&key, after.as_deref())
                .await?
                .map(|r| r.bib);
            assert_eq!(page.items, pair);
            after = page.next;
            assert_eq!(after.is_some(), i < 2);
        }
    }
    let mut reset = eligible.order_by(|s| s.points).clear_ordering();
    let (page, stats) = measure_queries(reset.page(1)).await;
    let first = page?.map(|row| row.bib);
    assert_eq!(first.items, [10, 12]);
    assert!(first.has_next);
    assert_eq!((stats.statements, stats.rows_returned), (1, 3));
    assert!(matches!(
        assert_queries(0, reset.page(0)).await,
        Err(Error::Invalid("page"))
    ));
    assert!(reset.refine(Filter::all()).limit(0).all().await?.is_empty());
    assert!(matches!(
        assert_queries(0, reset.refine(Filter::all()).limit(3).all()).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        assert_queries(0, reset.refine(Filter::all()).offset(1).all()).await,
        Err(Error::Invalid(_))
    ));
    let mut range = reset.offset(4).limit(3).offset(1).limit(2);
    let (rows, stats) = measure_queries(range.all()).await;
    assert_eq!(
        rows?.into_iter().map(|row| row.bib).collect::<Vec<_>>(),
        [12, 13]
    );
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));
    tx.commit().await
}
