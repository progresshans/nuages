use super::*;
use std::time::Duration;

pub(super) async fn exercise(
    app: &Application,
    a: Key<Team>,
    b: Key<Team>,
    engine: &str,
) -> Result<()> {
    let both = Team::filter(|t| t.id.is_in([a, b])).order_by(|t| t.id.asc());
    let mut reader = app.snapshot().await?;
    assert!(matches!(
        reader.lock_rows(&both, 1, LockMode::Wait).await,
        Err(Error::Forbidden)
    ));
    reader.rollback().await?;

    let mut owner = app.transaction().await?;
    assert!(owner.lock_rows(&both, 0, LockMode::Wait).await?.is_empty());
    let rows = owner.lock_rows(&both, 1, LockMode::Wait).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, a);
    if engine == "sqlite" {
        for mode in [LockMode::NoWait, LockMode::SkipLocked] {
            assert!(matches!(
                owner.lock_rows(&both, 1, mode).await,
                Err(Error::UnsupportedLock)
            ));
        }
        return owner.commit().await;
    }

    // The owner keeps A locked throughout. No scheduling delay is needed
    // to create contention and no waiter can block this test indefinitely.
    let limit = Deadline::after(Duration::from_secs(5))?;
    let mut other = app.transaction_with(&limit).await?;
    let result = other
        .savepoint(async |tx| tx.lock_rows(&both, 1, LockMode::NoWait).await)
        .await;
    assert!(matches!(result, Err(Error::LockBusy)));
    let available = other.lock_rows(&both, 2, LockMode::SkipLocked).await?;
    assert_eq!(available.len(), 1);
    assert_eq!(available[0].id, b);
    let mut third = app.transaction_with(&limit).await?;
    assert!(
        third
            .lock_rows(&both, 2, LockMode::SkipLocked)
            .await?
            .is_empty()
    );
    owner.rollback().await?;
    let available = third.lock_rows(&both, 2, LockMode::SkipLocked).await?;
    assert_eq!(available.len(), 1);
    assert_eq!(available[0].id, a);
    other.commit().await?;
    let rows = third.lock_rows(&both, 2, LockMode::NoWait).await?;
    assert_eq!(rows.iter().map(|t| t.id).collect::<Vec<_>>(), [a, b]);
    third.commit().await
}
