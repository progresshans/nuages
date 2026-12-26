use super::*;

pub(super) async fn exercise(
    tx: &mut Transaction,
    expensive: &Query<Talk>,
    jazz: UuidKey<Event>,
    blues: UuidKey<Event>,
) -> Result<()> {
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
