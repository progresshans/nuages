use crate::{Result, db::Pool};

#[tokio::test]
async fn closed_pool_is_a_failed_checkout_not_a_cancellation() -> Result<()> {
    let pool = Pool::from(sqlx::SqlitePool::connect("sqlite::memory:").await?);
    let metrics = pool.metrics().clone();
    pool.close().await;
    assert!(pool.acquire().await.is_err());
    let db = metrics.database_snapshot();
    assert_eq!(
        (db.attempts, db.pending, db.failures, db.cancelled),
        (1, 0, 1, 0)
    );
    Ok(())
}
