//! All sales and talks have their own visibility and team boundaries.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "reports.Team", table = "report_team")]
struct Team {
    id: Key<Self>,
    code: String,
}

#[derive(Model)]
#[model(name="reports.Event",table="report_event",scope=team)]
struct Event {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    team: Ref<Team>,
    title: String,
    published: bool,
}

type Usd = Decimal<12, 2>;
#[derive(Model)]
#[model(name="reports.Talk",table="report_talk",scope=team)]
struct Talk {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    team: Ref<Team>,
    #[column(on_delete=Restrict)]
    event: UuidRef<Event>,
    title: String,
    price: Usd,
    visible: bool,
    rating: Option<i64>,
    #[column(private)]
    cost: i64,
}

#[derive(Model)]
#[model(name="reports.Attendance",table="report_attendance",scope=team,index(team,event))]
struct Attendance {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    team: Ref<Team>,
    #[column(on_delete=Restrict)]
    event: UuidRef<Event>,
    checked_in: bool,
}

pub(super) fn register(app: App) -> App {
    app.model::<Team>()
        .model::<Event>()
        .model::<Talk>()
        .model::<Attendance>()
}

pub(super) async fn exercise(app: &Application, _: &std::path::Path) -> Result<()> {
    let mut tx = app.transaction().await?;
    let team = tx.insert(vec![Team::CODE.set("A".into())]).await?.id;
    let other = tx.insert(vec![Team::CODE.set("B".into())]).await?.id;
    let visible = Query::new(Talk::VISIBLE.eq(true));
    let totals = (
        Talk::ID.count().named("talks"),
        Talk::PRICE.sum().named("total"),
        Talk::PRICE.max().named("highest"),
    );
    assert!(matches!(
        tx.aggregate(&visible, totals).await,
        Err(Error::Forbidden)
    ));
    tx.scope(team)?;
    let event = |name: &str| {
        vec![
            Event::TITLE.set(name.to_owned()),
            Event::PUBLISHED.set(true),
        ]
    };
    let jazz = tx.insert(event("Festival")).await?.id;
    let blues = tx.insert(event("Blues")).await?.id;
    let _empty = tx.insert(event("Later")).await?.id;
    let add = |id, title: &str, amount: &str, rating, visible| -> Result<Vec<Assignment<Talk>>> {
        Ok(vec![
            Talk::EVENT.set(UuidRef::new(id)),
            Talk::TITLE.set(title.to_owned()),
            Talk::PRICE.set(amount.parse()?),
            Talk::RATING.set(rating),
            Talk::VISIBLE.set(visible),
            Talk::COST.set(1),
        ])
    };
    // Equal-priced talks are independent. A hidden row must contribute
    // neither to totals nor to the highest visible price.
    tx.insert_many(vec![
        add(jazz, "Waltz", "19.99", Some(5), true)?,
        add(jazz, "Swing", "19.99", Some(5), true)?,
        add(jazz, "Quartet", "0.02", Some(4), true)?,
        add(jazz, "Draft", "2000.00", None, false)?,
        add(blues, "Late", "9.99", None, true)?,
    ])
    .await?;
    for checked_in in [true, true, false] {
        tx.insert(vec![
            Attendance::EVENT.set(UuidRef::new(jazz)),
            Attendance::CHECKED_IN.set(checked_in),
        ])
        .await?;
    }
    let events = Query::new(Event::PUBLISHED.eq(true)).order_by(Event::TITLE.asc());
    let checked = Query::new(Attendance::CHECKED_IN.eq(true));
    let expensive = visible.clone().order_by(Talk::PRICE.desc());
    let metrics = (
        checked.related_measure(Attendance::EVENT, Attendance::ID.count()),
        visible.related_measure(Talk::EVENT, Talk::PRICE.sum()),
        expensive.related_first(Talk::EVENT, Talk::TITLE),
    );
    let select = events.project((Event::ID, Event::TITLE));
    fn send<T: Send>(t: T) -> T {
        t
    }
    let page = send(tx.annotate_page(select, metrics, 1, 2)).await?;
    assert!(page.has_next);
    assert_eq!(
        page.items,
        [
            (
                (blues, "Blues".to_string()),
                (0, Some("9.99".parse()?), Some("Late".into()))
            ),
            (
                (jazz, "Festival".to_string()),
                (2, Some("40.00".parse()?), Some("Waltz".into()))
            )
        ]
    );
    let second = tx.annotate_page(select, metrics, 2, 2).await?;
    assert!(!second.has_next);
    assert_eq!(second.items[0].1, (0, None, None));
    assert!(matches!(
        tx.annotate_page(
            select,
            expensive.related_first(Talk::EVENT, Talk::COST),
            1,
            2
        )
        .await,
        Err(Error::Forbidden)
    ));
    for (ranking, ranks) in [
        (Ranking::RowNumber, [1, 2, 3]),
        (Ranking::Rank, [1, 1, 3]),
        (Ranking::DenseRank, [1, 1, 2]),
    ] {
        let by_price = expensive.clone().filter(Talk::EVENT.belongs_to(jazz));
        let rows = tx
            .ranked_page(
                by_price
                    .project((Talk::TITLE, Talk::PRICE))
                    .partition_by(Talk::EVENT, ranking),
                1,
                10,
            )
            .await?;
        assert_eq!(rows.items.iter().map(|v| v.rank).collect::<Vec<_>>(), ranks);
        assert_eq!(rows.items[0].value.0, "Waltz");
        assert_eq!(rows.items[1].value.0, "Swing");
        assert!(rows.items.iter().all(|v| v.partition.id() == jazz));
    }
    let top = || {
        expensive
            .project(Talk::TITLE)
            .partition_by(Talk::EVENT, Ranking::Rank)
            .top(1)
    };
    let first = tx.ranked_page(top(), 1, 2).await?;
    let last = tx.ranked_page(top(), 2, 2).await?;
    assert!(first.has_next && !last.has_next);
    let mut titles = first
        .items
        .into_iter()
        .chain(last.items)
        .map(|v| v.value)
        .collect::<Vec<_>>();
    titles.sort();
    assert_eq!(titles, ["Late", "Swing", "Waltz"]);
    let groups = tx
        .grouped(
            visible
                .group_by(Talk::EVENT)
                .having(Talk::ID.count().gte(2))
                .having(Talk::PRICE.sum().gt("39.99".parse()?)),
            totals,
        )
        .await?;
    assert_eq!(
        groups,
        [(
            UuidRef::new(jazz),
            (3, Some("40.00".parse()?), Some("19.99".parse()?))
        )]
    );
    assert_eq!(
        tx.aggregate(
            &visible,
            (
                Talk::RATING.count(),
                Talk::RATING.count_distinct(),
                Talk::RATING.min(),
                Talk::RATING.sum()
            )
        )
        .await?,
        (3, 2, Some(4), Some(14))
    );
    let by_rating = tx
        .grouped(visible.group_by(Talk::RATING), Talk::ID.count())
        .await?;
    assert_eq!(by_rating, [(Some(4), 1), (Some(5), 2), (None, 1)]);
    let no_matches = visible.clone().filter(Talk::ID.is_in([]));
    assert_eq!(tx.aggregate(&no_matches, totals).await?, (0, None, None));
    assert!(
        tx.grouped(no_matches.group_by(Talk::EVENT), totals)
            .await?
            .is_empty()
    );
    assert!(matches!(
        tx.aggregate(&visible, Talk::COST.sum()).await,
        Err(Error::Forbidden)
    ));
    assert!(
        tx.aggregate(
            &visible,
            (Talk::ID.count().named("n"), Talk::PRICE.sum().named("N"))
        )
        .await
        .is_err()
    );
    tx.commit().await?;
    let mut tx = app.transaction().await?;
    tx.scope(other)?;
    assert!(
        tx.annotate_page(select, metrics, 1, 2)
            .await?
            .items
            .is_empty()
    );
    assert_eq!(tx.aggregate(&visible, totals).await?, (0, None, None));
    let third = tx.insert(event("Other")).await?.id;
    tx.insert_many(vec![
        add(third, "A", "9999999999.99", None, true)?,
        add(third, "B", "0.01", None, true)?,
    ])
    .await?;
    assert!(matches!(
        tx.aggregate(&visible, Talk::PRICE.sum()).await,
        Err(Error::Constraint)
    ));
    tx.rollback().await
}
