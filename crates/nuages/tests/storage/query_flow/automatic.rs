//! One instant per statement, including native server codecs and upserts.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "stock.Log", table = "stock_clock_log")]
struct Log {
    id: Key<Self>,
    #[column(unique, max_len = 48)]
    code: String,
    amount: i64,
    #[column(auto_now_add)]
    created: UtcDateTime,
    #[column(auto_now, native)]
    changed: UtcDateTime,
}

pub(super) fn register(app: App) -> App {
    app.model::<Log>()
}

fn row(code: &str, amount: i64) -> Vec<Assignment<Log>> {
    vec![Log::CODE.set(code.into()), Log::AMOUNT.set(amount)]
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let start = UtcDateTime::now()?;
    let mut tx = app.transaction().await?;
    let one = tx.insert(row("one", 1)).await?;
    assert!(one.created >= start);
    assert_eq!(one.changed, one.created);
    let unchanged = tx
        .get_or_create([Log::CODE.set("one".into())], [Log::AMOUNT.set(7)])
        .await?;
    assert!(!unchanged.1);
    assert_eq!(unchanged.0.changed, one.changed);
    tx.insert_many(vec![row("two", 2), row("three", 3)]).await?;
    let all = Log::query();
    let others = tx.all(&Log::filter(|l| l.amount.gt(1))).await?;
    assert_eq!(others.len(), 2);
    assert_eq!(others[0].created, others[1].changed);
    let touched = UtcDateTime::now()?;
    tx.update_many(
        &all,
        vec![
            (others[0].id, None, vec![Log::AMOUNT.set(7)]),
            (others[1].id, None, vec![Log::AMOUNT.set(8)]),
        ],
    )
    .await?;
    let two = tx.get(&all, others[0].id).await?;
    assert_eq!(two.created, others[0].created);
    assert!(two.changed >= touched);
    assert_eq!(two.changed, tx.get(&all, others[1].id).await?.changed);
    assert_eq!(
        tx.insert_many_on_conflict(vec![row("one", 55)], Log::CODE, OnConflict::Ignore)
            .await?,
        0
    );
    assert_eq!(tx.get(&all, one.id).await?.changed, one.changed);
    let before_upsert = UtcDateTime::now()?;
    assert_eq!(
        tx.insert_many_on_conflict(
            vec![row("one", 5), row("four", 4)],
            Log::CODE,
            OnConflict::Update
        )
        .await?,
        2
    );
    let updated = tx.get(&all, one.id).await?;
    assert_eq!((updated.amount, updated.created), (5, one.created));
    assert!(updated.changed >= before_upsert);
    let before_change = UtcDateTime::now()?;
    assert_eq!(tx.update_where(&all, vec![Log::AMOUNT.set(9)]).await?, 4);
    let mut values = tx.all(&all).await?;
    let instant = values.pop().unwrap().changed;
    assert!(instant >= before_change && values.iter().all(|l| l.changed == instant));
    let after = tx
        .update(&all, one.id, None, vec![Log::AMOUNT.set(2)])
        .await?;
    assert_eq!(after.created, one.created);
    assert!(after.changed >= instant);
    // Both ends are regular MySQL groups. A collision in the middle can
    // refresh that group's recovery writes, never the rest of the batch.
    for (batch, conflict) in [(10, false), (11, true)] {
        let rows = (0..400)
            .map(|index| {
                if conflict && index == 200 {
                    row("one", batch)
                } else {
                    row(&format!("group-{batch}-{index:03}"), batch)
                }
            })
            .collect();
        assert_eq!(
            tx.insert_many_on_conflict(rows, Log::CODE, OnConflict::Update)
                .await?,
            400
        );
        let inserted = tx
            .all(
                &Log::filter(|l| l.code.starts_with(&format!("group-{batch}-")))
                    .order_by(|l| l.code.asc()),
            )
            .await?;
        assert_eq!(inserted.len(), if conflict { 399 } else { 400 });
        assert_eq!(
            inserted.first().unwrap().created,
            inserted.last().unwrap().created
        );
        assert!(inserted.iter().all(|log| log.created == log.changed));
        if conflict {
            let replaced = tx.get(&all, one.id).await?;
            assert_eq!((replaced.amount, replaced.created), (batch, one.created));
        } else {
            assert!(
                inserted
                    .iter()
                    .all(|log| log.created == inserted[0].created)
            );
        }
    }
    tx.commit().await?;

    // Explicit storage assignments must fail even on filtered writes that
    // would otherwise change no rows.
    let mut tx = app.transaction().await?;
    let mut forged = row("other", 0);
    forged.push(Log::CREATED.set(start));
    assert!(matches!(
        tx.insert(forged).await,
        Err(Error::Invalid("created"))
    ));
    let empty = Log::filter(|l| l.amount.lt(0));
    assert!(matches!(
        tx.update_where(&empty, vec![Log::CHANGED.set(start)]).await,
        Err(Error::Invalid("changed"))
    ));
    tx.rollback().await?;
    Ok(())
}
