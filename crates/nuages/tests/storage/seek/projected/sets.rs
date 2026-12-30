use super::*;

#[derive(Model)]
#[model(name = "seek.Hidden", table = "seek_hidden")]
struct Hidden {
    id: Key<Self>,
    label: String,
}

pub(super) async fn check(tx: &mut Transaction, entries: &QuerySet<Entry>) -> Result<()> {
    let e = Entry::cols();
    let a = entries.refine(e.weight.is_null() | e.weight.eq(Some(1)));
    let b = entries.refine(e.weight.gt(0));
    let left = a.project(e.weight);
    let right = b.project(e.weight);
    let set = left
        .union(right)
        .order_by_expr(e.weight.desc().nulls_first());
    assert_eq!(set.page(tx, 1, 2).await?.items, [None, Some(3)]);
    assert_eq!(set.page(tx, 2, 2).await?.items, [Some(1)]);
    assert_eq!(
        left.intersection(right).page(tx, 1, 8).await?.items,
        [Some(1)]
    );
    assert_eq!(left.difference(right).page(tx, 1, 8).await?.items, [None]);
    // NULL matches NULL for set membership. Repeated NULLs produce one
    // result row, which counts as present even though its value is absent.
    let missing = entries.refine(e.weight.is_null());
    let nulls = left.intersection(missing.project(e.weight));
    assert_eq!(nulls.all(tx).await?, [None]);
    assert_eq!(nulls.count(tx).await?, 1);
    assert!(nulls.exists(tx).await?);
    let capped = nulls.limit(0);
    assert_eq!(capped.count(tx).await?, 0);
    assert!(!capped.exists(tx).await?);
    assert!(capped.page(tx, 1, 1).await?.items.is_empty());
    let combined = left
        .union_all(right)
        .order_by_expr(e.weight.desc())
        .limit(7);
    assert_eq!(combined.count(tx).await?, 7);
    assert!(combined.exists(tx).await?);
    assert!(!left.union(right).limit(0).exists(tx).await?);
    let pair = a
        .project((e.weight.expr().named("left_weight"), e.label))
        .intersection(a.project((e.weight.expr().named("other_weight"), e.label)));
    assert_eq!(pair.count(tx).await?, 4);
    assert!(!left.difference(left).exists(tx).await?);
    let mut seen = vec![];
    assert_eq!(
        combined
            .stream(tx, |value| {
                seen.push(value);
                std::future::ready(Ok(()))
            })
            .await?,
        7
    );
    assert_eq!(
        seen,
        [
            Some(3),
            Some(1),
            Some(1),
            Some(1),
            Some(1),
            Some(1),
            Some(1)
        ]
    );
    let last = combined.page(tx, 2, 4).await?;
    assert_eq!(last.items, seen[4..]);
    assert!(!last.has_next);

    let all = left.union(right).intersection(right);
    assert_eq!(all.page(tx, 1, 9).await?.items, [Some(1), Some(3)]);
    let teams = Team::filter(|t| t.label.eq("A"));
    let labels = entries.project(e.label).union(teams.project(Team::LABEL));
    assert_eq!(labels.page(tx, 1, 10).await?.items.len(), 4);
    let text = e.label.concat("private input").named("tag");
    let calculated = entries
        .project(text.clone())
        .union(teams.project(Team::LABEL))
        .order_by_expr(text.asc());
    assert!(!calculated.preview_stream(tx)?.sql.contains("private input"));
    assert_eq!(calculated.page(tx, 1, 10).await?.items.len(), 4);
    assert_eq!(calculated.count(tx).await?, 4);
    assert!(calculated.exists(tx).await?);
    invalid_plans(tx, entries).await
}

// Reject an invalid final order or either branch before reading any rows,
// including on an empty slice. Count and existence must not skip validation
// when the optimizer could discard a sort or an expression.
async fn invalid_plans(tx: &mut Transaction, entries: &QuerySet<Entry>) -> Result<()> {
    let e = Entry::cols();
    let (result, stats) = nuages::data::measure_queries(async {
        let bad_order = entries
            .project(e.id)
            .union(entries.project(e.id))
            .order_by_expr((e.id.asc(), e.group.desc()));
        assert!(matches!(
            bad_order.preview_stream(tx),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            bad_order.page(tx, 1, 1).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(bad_order.all(tx).await, Err(Error::Invalid(_))));
        assert!(matches!(bad_order.count(tx).await, Err(Error::Invalid(_))));
        assert!(matches!(bad_order.exists(tx).await, Err(Error::Invalid(_))));

        let rhs = e.label.upper().named("other_label");
        let wrong_alias = entries
            .project(e.label.lower().named("first_label"))
            .intersection(entries.project(rhs.clone()))
            .order_by_expr(rhs.asc())
            .limit(0);
        assert!(matches!(
            wrong_alias.count(tx).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            wrong_alias.exists(tx).await,
            Err(Error::Invalid(_))
        ));

        let invalid_input = entries
            .project(e.label)
            .union_all(entries.project(e.label.substr(0, 1)));
        assert!(matches!(
            invalid_input.count(tx).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            invalid_input.exists(tx).await,
            Err(Error::Invalid(_))
        ));
        let hidden = Hidden::query();
        for denied in [
            entries
                .project(e.label)
                .union(entries.project(e.note.trim())),
            entries
                .project(e.label)
                .difference(hidden.project(Hidden::LABEL)),
        ] {
            assert!(matches!(denied.preview_stream(tx), Err(Error::Forbidden)));
            assert!(matches!(denied.count(tx).await, Err(Error::Forbidden)));
            assert!(matches!(denied.exists(tx).await, Err(Error::Forbidden)));
        }
        Ok::<_, Error>(())
    })
    .await;
    result?;
    assert_eq!(stats.statements, 0);
    Ok(())
}
