//! Nested reads retain each source's filters and organization on every engine.
use super::*;

pub(super) async fn reads(
    tx: &mut Transaction,
    events: &QuerySet<Event>,
    visible: &QuerySet<Talk>,
    checked: &QuerySet<Attendance>,
    jazz: UuidKey<Event>,
    blues: UuidKey<Event>,
) -> Result<()> {
    let attended =
        checked
            .subquery::<Talk>()
            .where_outer(Attendance::EVENT, Compare::Eq, Talk::EVENT)?;
    let talks = visible.refine(attended.exists());
    let with_talks = events.refine(talks.subquery::<Event>().related(Talk::EVENT)?.exists());
    let preview = tx.preview_all(&with_talks)?;
    // Event publication, visibility, admission and three different scope binds.
    assert_eq!(preview.bind_count, 6);
    assert_eq!(tx.keys(&with_talks).await?, [jazz]);
    assert_eq!(tx.count(&talks).await?, 3);

    let joined = Talk::EVENT.in_query(checked, Attendance::EVENT)?;
    assert_eq!(
        tx.keys(&visible.refine(joined)).await?,
        tx.keys(&talks).await?
    );
    let same = attended.contains(Attendance::EVENT, Talk::EVENT)?;
    assert_eq!(tx.count(&visible.refine(!same)).await?, 1);

    // SQL's NOT IN includes neither a NULL input nor a nonmatching value
    // when the inner projection contains a NULL.
    let selected = visible.refine(Talk::RATING.eq(Some(5)) | Talk::RATING.is_null());
    let member = Talk::RATING.in_query(&selected, Talk::RATING)?;
    assert_eq!(tx.count(&visible.refine(member.clone())).await?, 2);
    assert_eq!(tx.count(&visible.refine(!member)).await?, 0);
    let any = visible.subquery::<Event>();
    let matching = any.clone().related(Talk::EVENT)?;
    let priced = tx
        .annotate_page(
            events.project(Event::TITLE),
            (
                matching.first(Talk::TITLE)?,
                matching.first_optional(Talk::RATING)?,
                matching.first_expr(ValueExpr::literal(7_i64))?,
                any.first(Talk::TITLE)?,
            ),
            1,
            5,
        )
        .await?;
    assert_eq!(
        priced.items,
        [
            (
                "Blues".to_owned(),
                (
                    Some("Late".to_owned()),
                    None,
                    Some(7),
                    Some("Waltz".to_owned())
                )
            ),
            (
                "Festival".to_owned(),
                (
                    Some("Waltz".to_owned()),
                    Some(5),
                    Some(7),
                    Some("Waltz".to_owned())
                )
            ),
            (
                "Later".to_owned(),
                (None, None, None, Some("Waltz".to_owned()))
            ),
        ]
    );
    assert_eq!(
        tx.keys(&events.refine(matching.exists())).await?,
        [blues, jazz]
    );

    // Authorization cannot depend on whether an OR branch runs in the DB.
    let private = Talk::filter(|t| t.cost.gt(0));
    let hidden = events.refine(Filter::all() | !private.subquery::<Event>().exists());
    assert!(matches!(tx.count(&hidden).await, Err(Error::Forbidden)));
    assert!(matches!(any.first(Talk::COST), Err(Error::Forbidden)));
    assert!(matches!(any.first(Talk::RATING), Err(Error::Invalid(_))));
    assert!(matches!(
        any.first_optional_expr(ValueExpr::literal(Some(None::<i64>))),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        Talk::query()
            .order_by(|t| t.cost)
            .subquery::<Event>()
            .first(Talk::TITLE),
        Err(Error::Forbidden)
    ));
    let forged = Column::<Talk, UuidRef<Event>>::__new(Talk::TITLE.field());
    assert!(matches!(any.related(forged), Err(Error::Invalid(_))));
    let pending = Pending::query();
    let unregistered = pending.subquery::<Event>();
    let nested = events.refine(!unregistered.exists() | Filter::all());
    assert!(matches!(tx.preview_count(&nested), Err(Error::Forbidden)));
    assert!(matches!(
        tx.annotate_page(
            events.project(Event::ID),
            unregistered.first(Pending::ID)?,
            1,
            1
        )
        .await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

pub(super) async fn writes(
    app: &Application,
    team: Key<Team>,
    visible: &QuerySet<Talk>,
) -> Result<()> {
    let mut tx = app.transaction().await?;
    tx.scope(team)?;
    // If each mutation changed the next row's view of the source, the
    // remaining talks would successively become the first visible talk.
    let earlier = visible
        .subquery::<Talk>()
        .where_outer(Talk::EVENT, Compare::Eq, Talk::EVENT)?
        .where_outer(Talk::ID, Compare::Lt, Talk::ID)?;
    let first = visible.refine(!earlier.exists());
    assert_eq!(
        tx.update_where(&first, vec![Talk::VISIBLE.set(false)])
            .await?,
        2
    );
    assert_eq!(tx.count(visible).await?, 2);
    tx.rollback().await
}
