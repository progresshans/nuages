//! Call existing SQL routines through the public extension point. These
//! fixtures use functions provided by the engines, with no connection hooks.
use super::*;

db_function! { Clean(Option<String>) -> Option<String> { sql_name = "trim" } }
db_function! { Fallback(Option<String>, String) -> String { sql_name = "coalesce" } }
db_function! {
    Substitute(text: String, from: String, to: String) -> String { sql_name = "replace" }
}
db_function! { Unless(i64, i64) -> Option<i64> { sql_name = "nullif" } }
db_aggregate! { Cheapest(Option<i64>) -> Option<i64> { sql_name = "min" } }
db_aggregate! { UniqueLabels(String) -> i64 { sql_name = "count" } }

pub(super) async fn exercise(app: &Application, event: UuidKey<Event>, engine: &str) -> Result<()> {
    let mut tx = app.transaction().await?;
    tx.scope(event)?;
    let l = Line::cols();
    let rows = Line::query();
    let first = tx.insert(line("A_1", 1, 4, None, Some("  한  "))).await?.id;
    tx.insert(line("A_1", 1, 3, None, None)).await?;
    tx.insert(line("B_1", 2, 0, None, None)).await?;
    let marker = "x'_% --";
    let label = Substitute::call(l.aisle, "_", marker);
    let matched = rows.refine(label.clone().eq(&format!("A{marker}1")));
    let preview = tx.preview_all(&matched)?;
    assert!(!preview.sql.contains(marker));
    assert_eq!(tx.count(&matched).await?, 2);

    let caption = Fallback::call(Clean::call(l.caption), l.aisle).named("title");
    let prices = Unless::call(l.price, 0);
    let displayed = rows
        .project((caption.clone(), prices.clone(), Clean::call(l.caption)))
        .page(&mut tx, 1, 5)
        .await?;
    assert_eq!(
        displayed.items,
        [
            ("한".into(), Some(4), Some("한".into())),
            ("A_1".into(), Some(3), None),
            ("B_1".into(), None, None),
        ]
    );
    // A literal SQL NULL is bound with the input type, even though the
    // result of the enclosing function is required.
    let fallback = rows
        .project((Fallback::call(None, l.aisle), Clean::call(l.aisle.trim())))
        .page(&mut tx, 1, 1)
        .await?;
    assert_eq!(fallback.items, [("A_1".into(), Some("A_1".into()))]);

    let lowest = Cheapest::call(prices).filter(l.price.lt(4)).named("lowest");
    let distinct = UniqueLabels::call(label).distinct();
    assert_eq!(
        tx.aggregate(&rows, (lowest.clone(), distinct)).await?,
        (Some(3), 2)
    );
    assert_eq!(
        tx.aggregate(&rows.refine(Filter::none()), lowest.clone())
            .await?,
        None
    );
    let groups = rows
        .clone()
        .group_by(|l| l.aisle.substr(1, 1))
        .having(lowest.lt(4))
        .order_by_expr(lowest.desc());
    assert_eq!(tx.grouped(groups, lowest).await?, [("A".into(), Some(3))]);
    let updated = tx
        .update(&rows, first, None, vec![l.aisle.set_expr(caption)])
        .await?;
    assert_eq!(updated.aisle, "한");

    let hidden = Substitute::call(l.aisle, "absent", l.cost.expr().as_text());
    assert!(matches!(
        tx.count(&rows.refine(hidden.clone().eq("A"))).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.aggregate(&rows, UniqueLabels::call(hidden)).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.update_where(
            &rows,
            vec![
                l.price.set(10),
                l.discount.set_expr(Unless::call(l.units, l.price))
            ]
        )
        .await,
        Err(Error::Invalid(_))
    ));

    db_function! { Embedded(String) -> String { sql_name = "trim", backends = [sqlite] } }
    db_function! { Server(String) -> String { sql_name = "trim", backends = [postgres, mysql] } }
    let embedded = rows.refine(Embedded::call(l.aisle).eq("한"));
    let server = rows.refine(Server::call(l.aisle).eq("한"));
    let (available, unsupported) = if engine == "sqlite" {
        (embedded, server)
    } else {
        (server, embedded)
    };
    assert_eq!(tx.count(&available).await?, 1);
    assert!(matches!(
        tx.preview_all(&unsupported),
        Err(Error::Invalid(_))
    ));

    // A wrong return contract must not turn an unexpected SQL NULL
    // into a seemingly valid zero or empty string.
    db_function! { WrongResult(i64, i64) -> i64 { sql_name = "nullif" } }
    db_aggregate! { WrongEmpty(i64) -> i64 { sql_name = "min" } }
    assert!(matches!(
        rows.project(WrongResult::call(l.price, l.price))
            .page(&mut tx, 1, 1)
            .await,
        Err(Error::Storage)
    ));
    assert!(matches!(
        tx.aggregate(&rows.refine(Filter::none()), WrongEmpty::call(l.units))
            .await,
        Err(Error::Storage)
    ));

    // The declaration emits a call only. No function is installed, and a
    // server lookup failure is distinct from a declared backend mismatch.
    db_function! { Missing(String) -> String { sql_name = "nuages_test_missing_function" } }
    let missing = rows.refine(Missing::call(l.aisle).eq("unused"));
    assert!(tx.preview_all(&missing).is_ok());
    assert!(matches!(tx.count(&missing).await, Err(Error::Storage)));
    tx.rollback().await
}
