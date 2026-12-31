//! One instant per statement, including native server codecs and upserts.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "stock.Log", table = "stock_clock_log")]
struct Log {
    id: Key<Self>,
    #[column(unique, max_len = 48)]
    code: String,
    #[column(db_comment = "Entry's quantity", index, db_tablespace = "pg_default")]
    amount: i64,
    #[column(auto_now_add)]
    created: UtcDateTime,
    #[column(auto_now, native)]
    changed: UtcDateTime,
}

fn initial() -> Option<i64> {
    Some(17)
}

#[derive(Model)]
#[model(name = "stock.Ticket", table = "stock_timed_ticket")]
struct Ticket {
    id: Key<Self>,
    #[column(unique, max_len = 40)]
    code: String,
    #[column(default_fn = Uuid::new_v4, max_len=36)]
    reference: Uuid,
    #[column(default_fn=initial)]
    marker: Option<i64>,
    #[column(db_default=now())]
    issued: UtcDateTime,
    #[column(native,db_default=now())]
    received: UtcDateTime,
    count: i64,
}

pub(super) fn register(app: App) -> App {
    app.model::<Log>().model::<Ticket>()
}

async fn inserted_defaults(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let row = |code: &str, n| vec![Ticket::CODE.set(code.into()), Ticket::COUNT.set(n)];
    let first = tx.insert(row("AA", 1)).await?;
    assert_eq!(first.marker, Some(17));
    assert_eq!(first.issued, first.received);
    assert!(first.issued > "2020-01-01T00:00:00Z".parse()?);
    let existing = tx
        .get_or_create([Ticket::CODE.set("AA".into())], [Ticket::COUNT.set(5)])
        .await?;
    assert!(!existing.1);
    assert_eq!(existing.0.reference, first.reference);
    let mut explicit = row("BB", 2);
    let stamp = "2000-04-01T12:00:00Z".parse()?;
    explicit.extend([Ticket::ISSUED.set(stamp), Ticket::MARKER.set(None)]);
    let second = tx.insert(explicit).await?;
    assert!(second.marker.is_none());
    assert_eq!(second.issued, stamp);
    assert_ne!(second.reference, first.reference);
    let mut previous = row("BB", 10);
    previous.push(Ticket::MARKER.set(Some(6)));
    let replacement = Uuid::new_v4()?;
    previous.push(Ticket::REFERENCE.set(replacement));
    tx.insert_many_on_conflict(
        vec![row("AA", 9), previous, row("CC", 11)],
        Ticket::CODE,
        OnConflict::Update,
    )
    .await?;
    let saved = tx.get(&Ticket::query(), first.id).await?;
    assert_eq!(
        (saved.count, saved.reference, saved.issued),
        (9, first.reference, first.issued)
    );
    let changed = tx.get(&Ticket::query(), second.id).await?;
    assert_eq!(
        (
            changed.count,
            changed.reference,
            changed.marker,
            changed.issued
        ),
        (10, replacement, Some(6), stamp)
    );
    tx.commit().await
}

fn row(code: &str, amount: i64) -> Vec<Assignment<Log>> {
    vec![Log::CODE.set(code.into()), Log::AMOUNT.set(amount)]
}

async fn annotations(project: &nuages::Project, engine: &str) -> Result<()> {
    let sql=match engine {
        "postgres"|"postgresql"=>"SELECT pg_catalog.col_description(a.attrelid,a.attnum) AS note
            FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class t ON a.attrelid=t.oid
            JOIN pg_catalog.pg_namespace n ON n.oid=t.relnamespace
            WHERE n.nspname=current_schema() AND CAST(t.relname AS TEXT)=? AND CAST(a.attname AS TEXT)=?",
        "mysql"=>"SELECT COLUMN_COMMENT AS note FROM information_schema.columns
            WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME=? AND COLUMN_NAME=?",
        _=>return Ok(()),
    };
    let notes = project
        .read_sql(sql)
        .bind("stock_clock_log")
        .bind("amount")
        .fetch(|row| row.get::<String>("note"))
        .await?;
    assert_eq!(notes, ["Entry's quantity"]);
    Ok(())
}

pub(super) async fn exercise(
    app: &Application,
    project: &nuages::Project,
    engine: &str,
) -> Result<()> {
    annotations(project, engine).await?;
    inserted_defaults(app).await?;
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
