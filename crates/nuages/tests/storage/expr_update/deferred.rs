//! Only the current result can reuse its field values. An explicit writer
//! in the same application must invalidate them as soon as it commits.
use super::*;
use nuages::data::assert_queries;

pub(super) async fn check(app: &Application) -> Result<()> {
    app.scope(async {
        let root = Folder::create([Folder::ACTIVE.set(true), Folder::PRIORITY.set(1)]).await?;
        let child = Folder::create([
            Folder::ACTIVE.set(true),
            Folder::PRIORITY.set(0),
            Folder::PARENT.set(Some(Ref::new(root.id))),
        ])
        .await?;
        let visible = Folder::filter(|f| f.parent.active.eq(true))
            .fetch_mode(FetchMode::Peers)
            .get(child.id)
            .await?;
        assert_eq!(visible.load(|f| f.parent.priority).await?, Some(1));
        let mut tx = app.transaction().await?;
        tx.update(
            &Folder::query(),
            root.id,
            None,
            vec![Folder::PRIORITY.set(2)],
        )
        .await?;
        tx.commit().await?;
        assert_eq!(
            assert_queries(1, visible.load(|f| f.parent.priority)).await?,
            Some(2)
        );

        let mut tx = app.transaction().await?;
        tx.update(
            &Folder::query(),
            root.id,
            None,
            vec![Folder::ACTIVE.set(false)],
        )
        .await?;
        tx.rollback().await?;
        assert_eq!(
            assert_queries(0, visible.load(|f| f.parent.priority)).await?,
            Some(2)
        );
        Folder::update(root.id, None, [Folder::ACTIVE.set(false)]).await?;
        // The parent key is still present but the original condition no longer
        // holds. A lazy read may not silently drop the filter.
        assert!(matches!(
            visible.load(|f| f.parent.priority).await,
            Err(Error::NotFound)
        ));
        Folder::update(root.id, None, [Folder::ACTIVE.set(true)]).await?;
        assert_eq!(visible.load(|f| f.parent.priority).await?, Some(2));

        // Cancel after a nested write, not merely before polling the future.
        let cancelled = atomic(async {
            let row = Folder::fetch_mode(FetchMode::Single).get(child.id).await?;
            assert_eq!(row.load(|f| f.parent.priority).await?, Some(2));
            let (ready, received) = tokio::sync::oneshot::channel();
            tokio::select! {
                result = atomic(async {
                    Folder::update(root.id,None,[Folder::PRIORITY.set(3)]).await?;
                    let _ = ready.send(());
                    std::future::pending::<Result<()>>().await
                }) => result?,
                signal = received => signal.map_err(|_| Error::Internal)?,
            }
            assert!(matches!(
                assert_queries(0, row.load(|f| f.parent.priority)).await,
                Err(Error::Storage)
            ));
            Ok(())
        })
        .await;
        assert!(matches!(cancelled, Err(Error::Storage)));
        assert_eq!(child.load(|f| f.parent.priority).await?, Some(2));
        Folder::delete(child.id, None).await?;
        Folder::delete(root.id, None).await?;
        Ok(())
    })
    .await
}
