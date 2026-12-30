use super::*;

pub(super) async fn exercise(
    tx: &mut Transaction,
    events: &QuerySet<Event>,
    engine: &str,
) -> Result<()> {
    let search = events.refine(Event::TITLE.icontains("Festival"));
    let limited = search.clone().limit(1);
    let all = tx.explain_all(&limited).await?;
    let page = tx.explain_page(&search, 1, 2).await?;
    let count = tx.explain_count(&search).await?;
    assert_eq!(all.bind_count, tx.preview_all(&limited)?.bind_count);
    assert_eq!(page.bind_count, tx.preview_page(&search, 1, 2)?.bind_count);
    assert_eq!(count.bind_count, tx.preview_count(&search)?.bind_count);
    for plan in [&all, &page, &count] {
        assert!(
            plan.nodes.iter().any(|step| step.table.is_some()),
            "{plan:?}"
        );
        assert!(plan.nodes.iter().all(|step| !step.operation.is_empty()));
        assert_eq!(
            plan.nodes.iter().any(|step| step.estimated_rows.is_some()),
            engine != "sqlite",
            "{plan:?}"
        );
        // PostgreSQL includes the bound filter in its full JSON plan.
        let visible = serde_json::to_string(plan)?.to_ascii_lowercase();
        assert!(!visible.contains("festival"));
        assert!(!visible.contains("filter"));
    }
    assert_eq!(tx.count(&search).await?, 1);
    assert!(matches!(
        tx.explain_page(events, 0, 20).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.explain_count(&Pending::query()).await,
        Err(Error::Forbidden)
    ));
    let hidden = events.refine(Filter::related(Pending::EVENT, Filter::all()));
    assert!(matches!(
        tx.explain_all(&hidden.limit(0)).await,
        Err(Error::Forbidden)
    ));

    let talks = Talk::query();
    let group = Talk::group_by(|t| t.event);
    let n = Talk::ID.count();
    let groups = tx.explain_grouped(&group, &n).await?;
    assert_eq!(
        groups.bind_count,
        tx.preview_grouped(&group, &n)?.bind_count
    );
    assert!(talks.project(Talk::COST).explain_stream(tx).await.is_err());

    let ids = events.project(Event::ID);
    let key = CursorKey::generate()?;
    let token = ids.cursor_page(tx, &key, None, 1).await?.next.unwrap();
    let after = Some(token.as_str());
    let next = ids.explain_cursor(tx, &key, after, 1).await?;
    assert_eq!(
        next.bind_count,
        ids.preview_cursor(tx, &key, after, 1)?.bind_count
    );
    assert!(tx.explain_cursor(events, &key, after, 1).await.is_err());
    let full = tx.explain_cursor(events, &key, None, 1).await?;
    assert!(next.bind_count > full.bind_count);
    let distinct = events.project(Event::TITLE).distinct().limit(2);
    assert_eq!(
        distinct.explain_stream(tx).await?.bind_count,
        distinct.preview_stream(tx)?.bind_count,
    );
    let union = ids.union_all(ids);
    assert_eq!(
        union.explain_stream(tx).await?.bind_count,
        union.preview_stream(tx)?.bind_count,
    );
    Ok(())
}
