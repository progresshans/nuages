//! All sales and talks have their own visibility and team boundaries.
use nuages::prelude::*;

mod aggregates;
mod explain;
mod projections;
pub(super) mod resource;
mod subqueries;
mod windows;

#[derive(Model)]
#[model(name = "reports.Team", table = "report_team")]
struct Team {
    id: Key<Self>,
    code: String,
}

#[derive(Model)]
#[model(name = "reports.Event", table = "report_event", scope = team,
        has_many(talks = Talk::EVENT), has_many(attendance = Attendance::EVENT),
        has_many(pending = Pending::EVENT))]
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

// Unregistered even though a typed predicate can refer to it.
#[derive(Model)]
#[model(name = "reports.Pending", table = "report_pending")]
struct Pending {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    event: UuidRef<Event>,
}

async fn previews(
    tx: &mut Transaction,
    events: &QuerySet<Event>,
    engine: &str,
    jazz: UuidKey<Event>,
) -> Result<()> {
    let search = |term| events.refine(Filter::related(Talk::EVENT, Talk::TITLE.icontains(term)));
    let jazz_events = search("WALTZ");
    let all = tx.preview_all(&jazz_events)?;
    let page = tx.preview_page(&jazz_events, 1, 20)?;
    let count = tx.preview_count(&jazz_events)?;
    // Published, both organization checks and the related search. Pagination
    // alone adds a bound lookahead limit and offset.
    assert_eq!(
        (all.bind_count, page.bind_count, count.bind_count),
        (4, 6, 4)
    );
    assert!(all.sql.contains("ORDER BY") && !all.sql.contains("LIMIT"));
    assert!(count.sql.contains("COUNT(*)") && !count.sql.contains("ORDER BY"));
    assert!(page.sql.contains("EXISTS") && page.sql.contains("LIMIT"));
    if engine == "postgresql" {
        assert!(page.sql.contains("LIMIT $5 OFFSET $6"));
        assert!(!page.sql.contains('?'));
    } else {
        assert_eq!(page.sql.matches('?').count(), 6);
    }
    // Even the ASCII case-folding substitutions in MySQL are not displayed.
    // Different terms and page bounds with the same structure look alike.
    assert_eq!(page, tx.preview_page(&search("BLUES"), 17, 8)?);
    assert!(!format!("{page:?}").to_lowercase().contains("waltz"));
    assert!(matches!(
        tx.preview_page(&jazz_events, 0, 20),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.preview_count(&Pending::query()),
        Err(Error::Forbidden)
    ));
    let hidden = events.refine(Filter::related(Pending::EVENT, Filter::all()));
    assert!(matches!(tx.preview_all(&hidden), Err(Error::Forbidden)));
    assert!(matches!(tx.count(&hidden).await, Err(Error::Forbidden)));
    assert!(matches!(
        tx.get_many(&hidden, &[]).await,
        Err(Error::Forbidden)
    ));
    // Even an empty result must check the related model's permission.
    let empty = hidden.limit(0);
    assert!(matches!(tx.preview_all(&empty), Err(Error::Forbidden)));
    assert!(matches!(tx.all(&empty).await, Err(Error::Forbidden)));

    // Refinement and inspection leave the base plan and its ordering intact.
    assert_eq!(tx.page(&jazz_events, 1, 20).await?.items[0].id, jazz);
    assert_eq!(tx.count(&jazz_events).await?, 1);
    assert_eq!(tx.count(events).await?, 3);
    Ok(())
}

async fn row_bounds(
    tx: &mut Transaction,
    events: &QuerySet<Event>,
    jazz: UuidKey<Event>,
) -> Result<nuages::data::BoundedRows<Event>> {
    // Title order is Blues, Festival, Later. A limit must not request
    // the next item, even though page(1, 1) sets has_next.
    let first = events.clone().limit(1);
    let unbounded = tx.preview_all(&std::sync::Arc::new(events.clone()))?;
    assert_eq!(tx.preview_all(&first)?.bind_count, unbounded.bind_count + 1);
    let first_rows = tx.all::<Event>(&first).await?;
    assert_eq!(first_rows.len(), 1);
    assert_eq!(first_rows[0].title, "Blues");
    assert!(tx.page(events, 1, 1).await?.has_next);
    assert!(tx.all(&first.clone().limit(0)).await?.is_empty());

    let second = first.offset(1);
    let preview = tx.preview_all(&second)?;
    assert_eq!(preview.bind_count, unbounded.bind_count + 2);
    assert_eq!(preview, tx.preview_all(&events.clone().offset(7).limit(4))?);
    let rows = tx.all(&second).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, jazz);

    let tail = events.clone().offset(1);
    assert_eq!(tx.preview_all(&tail)?.bind_count, unbounded.bind_count + 1);
    let mut titles = vec![];
    let count = tx
        .stream(&tail, |row| {
            titles.push(row.title);
            std::future::ready(Ok(()))
        })
        .await?;
    assert_eq!(count, 2);
    assert_eq!(titles, ["Festival", "Later"]);
    let replaced = std::sync::Arc::new(tail.offset(2).limit(1));
    assert_eq!(tx.all(&replaced).await?[0].title, "Later");
    assert!(tx.all(&events.clone().offset(u32::MAX)).await?.is_empty());
    Ok(second)
}

pub(super) async fn exercise(app: &Application, engine: &str) -> Result<()> {
    let mut tx = app.transaction().await?;
    let team = tx.insert(vec![Team::CODE.set("A".into())]).await?.id;
    let other = tx.insert(vec![Team::CODE.set("B".into())]).await?.id;
    let visible = QuerySet::new(Talk::VISIBLE.eq(true));
    let any_talk = Team::query().filter_expr(visible.subquery::<Team>().exists());
    assert!(matches!(tx.preview_all(&any_talk), Err(Error::Forbidden)));
    assert!(matches!(tx.preview_all(&visible), Err(Error::Forbidden)));
    assert!(matches!(
        tx.explain_all(&visible).await,
        Err(Error::Forbidden)
    ));
    let scoped_titles = visible.project_with(|c| c.title);
    let (unscoped, stats) = nuages::data::measure_queries(scoped_titles.all(&mut tx)).await;
    assert!(matches!(unscoped, Err(Error::Forbidden)));
    assert_eq!(stats.statements, 0);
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
    let events = Event::query()
        .filter_expr(Event::PUBLISHED.eq(true))
        .order_by_expr(Event::TITLE.asc());
    previews(&mut tx, &events, engine, jazz).await?;
    explain::exercise(&mut tx, &events, engine).await?;
    projections::exercise(&mut tx, &visible).await?;
    let second_event = row_bounds(&mut tx, &events, jazz).await?;
    let checked = QuerySet::new(Attendance::CHECKED_IN.eq(true));
    let expensive = visible.clone().order_by_expr(Talk::PRICE.desc());
    subqueries::reads(&mut tx, &events, &expensive, &checked, jazz, blues).await?;
    windows::exercise(&mut tx, &expensive, jazz, blues).await?;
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
        let by_price = expensive.clone().filter_expr(Talk::EVENT.belongs_to(jazz));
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
                .clone()
                .group_by(|t| t.event)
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
    aggregates::exercise(&mut tx, &visible, &events, jazz, blues).await?;
    let by_rating = tx
        .grouped(visible.clone().group_by(|t| t.rating), Talk::ID.count())
        .await?;
    assert_eq!(by_rating, [(Some(4), 1), (Some(5), 2), (None, 1)]);
    let no_matches = visible.refine(Talk::ID.is_in([]));
    assert_eq!(tx.aggregate(&no_matches, totals).await?, (0, None, None));
    assert!(
        tx.grouped(no_matches.group_by_expr(Talk::EVENT), totals)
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
    aggregates::current(app, team).await?;
    subqueries::writes(app, team, &visible).await?;
    let mut tx = app.transaction().await?;
    tx.scope(other)?;
    assert!(scoped_titles.all(&mut tx).await?.is_empty());
    // The uncorrelated subquery must not see the first team's talks.
    assert!(!tx.exists(&any_talk).await?);
    // The exact same bounded plan binds to the current transaction.
    assert!(tx.all(&second_event).await?.is_empty());
    assert!(
        expensive
            .project(Talk::TITLE)
            .window_by(Talk::EVENT, Talk::PRICE.sum().over(Rows::running()))
            .page(&mut tx, 1, 3)
            .await?
            .items
            .is_empty()
    );
    assert!(
        tx.annotate_page(select, metrics, 1, 2)
            .await?
            .items
            .is_empty()
    );
    assert_eq!(tx.aggregate(&visible, totals).await?, (0, None, None));
    let third = tx.insert(event("Other")).await?.id;
    // Reuse the same query on another team's transaction. A valid UUID
    // from the first team is indistinguishable from a missing key.
    let (scoped, stats) =
        nuages::data::measure_queries(tx.get_many(&events, &[jazz, third, blues, third])).await;
    let ids = scoped?
        .into_iter()
        .map(|event| event.map(|row| row.id))
        .collect::<Vec<_>>();
    assert_eq!(ids, [None, Some(third), None, Some(third)]);
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    tx.insert_many(vec![
        add(third, "A", "9999999999.99", Some(-1), true)?,
        add(third, "B", "0.01", Some(-2), true)?,
    ])
    .await?;
    assert!(matches!(
        tx.aggregate(&visible, Talk::PRICE.sum()).await,
        Err(Error::Constraint)
    ));
    // The mean can fit the declared type even when the sum does not.
    let (price, rating) = tx
        .aggregate(&visible, (Talk::PRICE.avg(), Talk::RATING.avg()))
        .await?;
    assert_eq!(
        price
            .unwrap()
            .decimal::<12, 2>(Rounding::Exact)?
            .to_string(),
        "5000000000.00"
    );
    assert_eq!(rating.unwrap().integer(Rounding::HalfEven)?, -2);
    tx.rollback().await
}
