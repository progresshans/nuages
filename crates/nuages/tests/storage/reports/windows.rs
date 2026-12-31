use super::*;
use nuages::data::{assert_queries, measure_queries};

pub(super) async fn exercise(
    tx: &mut Transaction,
    expensive: &QuerySet<Talk>,
    jazz: UuidKey<Event>,
    blues: UuidKey<Event>,
) -> Result<()> {
    ranked_collections(tx, expensive).await?;
    let t = Talk::cols();
    let festival = expensive.refine(t.event.belongs_to(jazz));
    let history = festival.project(t.title).window_by(
        t.event,
        (
            t.price.sum().over(Rows::running()),
            t.price.avg().over(Rows::preceding(1)),
            t.title.lag(1),
            t.rating.lead(1),
            Ranking::RowNumber,
            Ranking::Rank,
            Ranking::DenseRank,
        ),
    );
    fn send<T: Send>(t: T) -> T {
        t
    }
    let first = send(history.page(tx, 1, 2)).await?;
    let last = history.page(tx, 2, 2).await?;
    assert!(first.has_next && !last.has_next);
    assert_eq!(last.items.len(), 1);
    let rows = first
        .items
        .into_iter()
        .chain(last.items)
        .collect::<Vec<_>>();
    assert_eq!(
        rows.iter().map(|r| r.value.as_str()).collect::<Vec<_>>(),
        ["Waltz", "Swing", "Quartet"]
    );
    assert!(rows.iter().all(|r| r.partition.id() == jazz));
    for (i, row) in rows.iter().enumerate() {
        let (sum, avg, previous, next, position, rank, dense) = &row.computed;
        assert_eq!(sum.unwrap().scaled(), [1999, 3998, 4000][i]);
        let avg = avg.unwrap();
        assert_eq!(
            (avg.sum_units(), avg.count(), avg.scale()),
            [(1999, 1, 2), (3998, 2, 2), (2001, 2, 2)][i]
        );
        assert_eq!(previous.as_deref(), [None, Some("Waltz"), Some("Swing")][i]);
        assert_eq!(*next, [Some(5), Some(4), None][i]);
        assert_eq!(
            (*position, *rank, *dense),
            [(1, 1, 1), (2, 1, 1), (3, 3, 2)][i]
        );
    }
    let mut streamed = Vec::new();
    let count = history
        .stream(tx, |row| {
            streamed.push(row);
            std::future::ready(Ok(()))
        })
        .await?;
    assert_eq!(count, 3);
    assert_eq!(streamed, rows);

    // Empty inputs stay NULL, even in a non-empty partition. A filter
    // on one measure does not remove source rows or change its neighbours.
    let filtered = expensive
        .project(t.title)
        .window_by(
            t.event,
            (
                t.rating.avg().filter(t.rating.gte(5)).over(Rows::all()),
                t.rating.count().over(Rows::between(0, 1)),
                (t.rating.expr() + 1).lag(2),
                t.rating.sum().over(Rows::running()),
            ),
        )
        .page(tx, 1, 10)
        .await?;
    assert_eq!(filtered.items.len(), 4);
    let lonely = filtered
        .items
        .iter()
        .find(|r| r.partition.id() == blues)
        .unwrap();
    assert_eq!(lonely.computed, (None, 0, None, None));
    let end = filtered
        .items
        .iter()
        .find(|r| r.value == "Quartet")
        .unwrap();
    assert_eq!(end.computed.0.unwrap().sum_units(), 10);
    assert_eq!(end.computed.0.unwrap().count(), 2);
    assert_eq!(
        (end.computed.1, end.computed.2, end.computed.3),
        (1, Some(6), Some(14))
    );
    assert_eq!(
        filtered
            .items
            .iter()
            .find(|r| r.value == "Swing")
            .unwrap()
            .computed
            .1,
        2
    );

    let selected = expensive.project(t.id);
    assert!(matches!(
        selected
            .window_by(t.event, t.cost.lag(1))
            .page(tx, 1, 1)
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        selected
            .window_by(t.event, t.id.count().filter(t.cost.gt(0)).over(Rows::all()))
            .page(tx, 1, 1)
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        selected
            .window_by(t.event, t.price.sum().distinct().over(Rows::running()))
            .page(tx, 1, 1)
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        Talk::query()
            .project(t.title)
            .window_by(t.event, Ranking::DenseRank)
            .page(tx, 1, 1)
            .await,
        Err(Error::Invalid(_))
    ));
    Ok(())
}

async fn ranked_collections(tx: &mut Transaction, talks: &QuerySet<Talk>) -> Result<()> {
    let events = Event::filter(|e| e.published).order_by(|e| e.title.asc());
    let top = || {
        events
            .project(Event::TITLE)
            .partition_by(Event::PUBLISHED, Ranking::Rank)
            .top(2)
    };
    // The UUID is not a requested column. Only Blues belongs to this page,
    // so Festival's three visible talks must not be read for the lookahead.
    let first = assert_queries(1, top().load_page(tx, 1, 1)).await?;
    let (loaded, stats) =
        measure_queries(first.prefetch(Talk::EVENT, talks.project(Talk::TITLE))).await;
    let first = loaded?.into_page();
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    assert_eq!(
        (first.page, first.has_next, first.items.len()),
        (1, true, 1)
    );
    let (row, titles) = &first.items[0];
    assert_eq!((row.value.as_str(), row.rank), ("Blues", 1));
    assert_eq!(titles, &["Late"]);
    let last = top()
        .load_page(tx, 2, 1)
        .await?
        .prefetch(Talk::EVENT, talks.project(Talk::TITLE))
        .await?
        .into_page();
    assert_eq!((last.page, last.has_next, last.items.len()), (2, false, 1));
    let (row, titles) = &last.items[0];
    assert_eq!((row.value.as_str(), row.rank), ("Festival", 2));
    assert_eq!(titles, &["Waltz", "Swing", "Quartet"]);

    // A tied rank spans two pages. Keep the original key order and repeated
    // equal prices, and attach an empty collection to the childless parent.
    let peers = events.clone().order_by_expr(Event::PUBLISHED.desc());
    let tied = || {
        peers
            .project(Event::TITLE)
            .partition_by(Event::PUBLISHED, Ranking::Rank)
            .top(1)
    };
    for number in [1, 2] {
        let expected = tx.ranked_page(tied(), number, 2).await?;
        let parents = assert_queries(1, tied().load_page(tx, number, 2)).await?;
        let original = assert_queries(
            1,
            parents.attach_children(Talk::EVENT, talks.project(Talk::PRICE), |event, prices| {
                assert_eq!(event.rank, 1);
                let amounts = prices
                    .into_iter()
                    .map(|price| price.scaled())
                    .collect::<Vec<_>>();
                match event.value.as_str() {
                    "Blues" => assert_eq!(amounts, [999]),
                    "Festival" => assert_eq!(amounts, [1999, 1999, 2]),
                    "Later" => assert!(amounts.is_empty()),
                    _ => panic!("unexpected event"),
                }
                Ok(event)
            }),
        )
        .await?
        .into_page();
        assert_eq!(original.page, number);
        assert_eq!(original.has_next, number == 1);
        assert_eq!(original, expected);
    }

    let empty = top().load_page(tx, 3, 1).await?;
    let page = assert_queries(0, empty.prefetch(Talk::EVENT, talks.project(Talk::TITLE)))
        .await?
        .into_page();
    assert!(page.items.is_empty() && !page.has_next);
    // Empty pages still validate child access before the no-SQL shortcut.
    let empty = top().load_page(tx, 3, 1).await?;
    let pending = Pending::query();
    assert!(matches!(
        assert_queries(
            0,
            empty.prefetch(Pending::EVENT, pending.project(Pending::ID))
        )
        .await,
        Err(Error::Forbidden)
    ));
    let restricted = events.refine(Filter::related(Pending::EVENT, Filter::all()));
    let forbidden = restricted
        .project(Event::TITLE)
        .partition_by(Event::PUBLISHED, Ranking::Rank);
    assert!(matches!(
        assert_queries(0, forbidden.load_page(tx, 1, 1)).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}
