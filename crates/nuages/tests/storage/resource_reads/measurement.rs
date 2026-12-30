use nuages::{
    data::{QueryStats, assert_queries, measure_queries},
    prelude::*,
};

#[derive(Model)]
#[model(name = "stock.Part", table = "stock_part")]
struct Part {
    id: Key<Self>,
    #[column(unique)]
    code: i64,
}

fn counts(stats: QueryStats, statements: u64, returned: u64, affected: u64) {
    assert_eq!(
        (stats.statements, stats.rows_returned, stats.rows_affected),
        (statements, returned, affected)
    );
}

#[tokio::test]
async fn measuring_large_inputs_stays_small_and_defers_conversion_until_poll() {
    use std::{
        cell::Cell,
        future::Ready,
        mem::{size_of, size_of_val},
    };
    // Model a caller carrying data until IntoFuture is invoked. The wrapper's
    // size must not grow with this payload or convert the operation eagerly.
    struct Request<'a>(&'a Cell<usize>, [u8; 8192]);

    impl IntoFuture for Request<'_> {
        type IntoFuture = Ready<usize>;
        type Output = usize;
        fn into_future(self) -> Self::IntoFuture {
            self.0.set(self.0.get() + 1);
            std::future::ready(self.1.len())
        }
    }

    let calls = Cell::new(0);
    let request = || Request(&calls, [0; 8192]);
    let measured = measure_queries(request());
    let checked = assert_queries(0, request());
    assert!(size_of_val(&measured) < size_of::<Request<'_>>());
    assert!(size_of_val(&checked) < size_of::<Request<'_>>());
    assert_eq!(calls.get(), 0);
    let (len, stats) = measured.await;
    assert_eq!((len, stats.statements, calls.get()), (8192, 0, 1));
    assert_eq!(checked.await, len);
    assert_eq!(calls.get(), 2);
}

#[tokio::test]
async fn query_assertions_do_not_format_the_output_or_require_debug() {
    struct Hidden(&'static str);
    let ok = assert_queries(0, async { Hidden("private-output") }).await;
    assert_eq!(ok.0, "private-output");
    let task = tokio::spawn(assert_queries(1, async { "private-output" }));
    let panic = task.await.unwrap_err().into_panic();
    let message = panic.downcast_ref::<String>().unwrap();
    assert!(message.contains("measurement.rs:") && message.contains("statements: 0"));
    assert!(!message.contains("private-output"));
}

#[tokio::test]
async fn collecting_rows_drains_an_invalid_result_without_losing_the_snapshot() -> Result<()> {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let root = tempfile::tempdir()?;
    let project = App::new("Parts").project(root.path())?;
    let file = project.database_path().unwrap();
    std::fs::create_dir_all(file.parent().unwrap())?;
    let opts = SqliteConnectOptions::new()
        .filename(file)
        .create_if_missing(true);
    let mut db = SqliteConnection::connect_with(&opts).await?;
    // An externally managed database can contain an ID Nuages can't decode.
    sqlx::query("CREATE TABLE stock_part(id INTEGER PRIMARY KEY, code INTEGER NOT NULL UNIQUE)")
        .execute(&mut db)
        .await?;
    sqlx::query("WITH RECURSIVE series(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM series WHERE n<777)
                INSERT INTO stock_part(id, code) SELECT CASE WHEN n=312 THEN -n ELSE n END, n FROM series")
        .execute(&mut db)
        .await?;
    db.close().await?;
    project
        .existing()
        .model::<Part>()
        .read(async |tx| {
            let parts = Part::query().order_by(|c| c.code.asc());
            let (bad, stats) = measure_queries(tx.all(&parts)).await;
            assert!(bad.is_err());
            counts(stats, 1, 777, 0);
            let (last, stats) = measure_queries(tx.all(&parts.offset(312))).await;
            let last = last?;
            counts(stats, 1, 465, 0);
            assert_eq!(last.len(), 465);
            for (i, row) in (313..=777).zip(last) {
                assert_eq!((row.id.get(), row.code), (i, i));
            }
            Ok(())
        })
        .await
}

#[tokio::test]
async fn statement_counts_follow_the_future_and_include_lookahead_and_errors() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = App::new("Stock").model::<Part>().project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let all = Part::query();
    let entries = || (1..=4).map(|i| vec![Part::CODE.set(i)]).collect();
    let (write, stats) = measure_queries(async {
        let mut tx = app.transaction().await?;
        assert_eq!(tx.insert_many(entries()).await?, 4);
        tx.commit().await
    })
    .await;
    write?;
    counts(stats, 1, 0, 4);
    assert_eq!((stats.bind_count, stats.max_bind_count), (4, 4));
    assert_eq!(stats.fetches, 0);

    let mut tx = app.snapshot().await?;
    let (read, stats) = measure_queries(async {
        tx.preview_all(&all)?;
        assert!(matches!(
            tx.insert_many(entries()).await,
            Err(Error::Forbidden)
        ));
        let (page, inner) = measure_queries(tx.page(&all, 1, 2)).await;
        assert!(page?.has_next);
        counts(inner, 1, 3, 0);
        let missing = Part::filter(|p| p.code.gt(9));
        assert!(tx.first(&missing).await?.is_none());
        assert_eq!(tx.count(&missing).await?, 0);
        let row = tx.get(&all, Key::<Part>::new(1)?).await?;
        assert_eq!(row.code, 1);
        assert!(matches!(
            tx.get(&all, Key::<Part>::new(9)?).await,
            Err(Error::NotFound)
        ));
        tx.commit().await
    })
    .await;
    read?;
    counts(stats, 5, 5, 0);
    assert_eq!(stats.fetches, 5);

    // Include the actual page bounds, count repeated slots, and never
    // count previews. A stream with no matching rows is still dispatched.
    let mut tx = app.snapshot().await?;
    let small = Part::filter(|p| p.code.gt(99));
    let wide = Part::query().filter_expr(Part::CODE.is_in([1, 2, 3, 4]));
    let (work, outer) = measure_queries(async {
        let page_binds = tx.preview_page(&wide, 1, 3)?.bind_count as u64;
        let stream_binds = tx.preview_all(&small)?.bind_count as u64;
        let (page, inner) = measure_queries(tx.page(&wide, 1, 3)).await;
        assert!(page?.has_next);
        assert_eq!(
            (inner.bind_count, inner.max_bind_count),
            (page_binds, page_binds)
        );
        assert_eq!(tx.stream(&small, |_| async { Ok(()) }).await?, 0);
        Ok::<_, Error>((page_binds, stream_binds))
    })
    .await;
    let (page_binds, stream_binds) = work?;
    assert!(page_binds > stream_binds && stream_binds > 0);
    counts(outer, 2, 4, 0);
    assert_eq!(outer.bind_count, page_binds + stream_binds);
    assert_eq!(outer.max_bind_count, page_binds);
    tx.commit().await?;

    // Concurrent branches on one runtime thread have independent scopes.
    let mut left = app.snapshot().await?;
    let mut right = app.snapshot().await?;
    let limited = all.clone().limit(2);
    let ((result, a), (stream, b)) = tokio::join!(
        measure_queries(left.all(&limited)),
        measure_queries(right.stream(&all, |_| async { Ok(()) })),
    );
    assert_eq!(result?.len(), 2);
    assert_eq!(stream?, 4);
    counts(a, 1, 2, 0);
    counts(b, 1, 4, 0);
    assert_eq!((a.fetches, b.fetches), (1, 1));
    left.commit().await?;
    right.commit().await?;

    // Even a nested scope cancelled before returning its counters contributes
    // the work it actually dispatched to the outer measurement.
    let mut tx = app.snapshot().await?;
    let (value, stats) = measure_queries(async {
        let finished = tokio::sync::Notify::new();
        tokio::select! {
            _ = measure_queries(async {
                assert_eq!(tx.count(&all).await.unwrap(), 4);
                finished.notify_one();
                std::future::pending::<()>().await
            }) => unreachable!(),
            _ = finished.notified() => {}
        }
        tx.first(&all).await
    })
    .await;
    assert!(value?.is_some());
    counts(stats, 2, 2, 0);
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    let (duplicate, stats) = measure_queries(assert_queries(1, tx.insert_many(entries()))).await;
    assert!(matches!(duplicate, Err(Error::Duplicate)));
    counts(stats, 1, 0, 0);
    assert_eq!((stats.bind_count, stats.max_bind_count), (4, 4));
    assert_eq!(stats.fetches, 0);
    tx.rollback().await?;

    // A visitor can reject the first row even though the driver returned it.
    let mut tx = app.snapshot().await?;
    let (stopped, stats) =
        measure_queries(tx.stream(&all, |_| async { Err(Error::Invalid("visitor stopped")) }))
            .await;
    assert!(stopped.is_err());
    counts(stats, 1, 1, 0);
    drop(tx);

    let (child_result, stats) = measure_queries(async {
        tokio::spawn(async move {
            let mut child = app.snapshot().await?;
            let n = child.count(&all).await?;
            child.commit().await?;
            app.close().await;
            Ok::<_, Error>(n)
        })
        .await
        .unwrap()
    })
    .await;
    assert_eq!(child_result?, 4);
    counts(stats, 0, 0, 0);
    Ok(())
}
