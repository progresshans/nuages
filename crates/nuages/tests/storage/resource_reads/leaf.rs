//! A policy on the joined row must not filter, duplicate, or reorder parents.
//! Both models deliberately use the same physical column names.
use nuages::{data::measure_queries, prelude::*};
use serde_json::{Value, json};

#[derive(Model)]
#[model(name = "leaf.Label", table = "leaf_label")]
#[schema(fields(id, title, note))]
struct Label {
    id: UuidKey<Self>,
    title: String,
    note: Option<String>,
    active: bool,
}

impl Policy for Label {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::ACTIVE.eq(true)
    }
}

#[derive(Model)]
#[model(name = "leaf.Entry", table = "leaf_entry")]
#[schema(fields(id, title, label(read_only)))]
struct Entry {
    id: Key<Self>,
    title: String,
    #[column(on_delete=Restrict)]
    label: Option<UuidRef<Label>>,
}

impl Policy for Entry {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::TITLE.ne("internal")
    }
}

// The label itself is global. A second mount restricts it through a
// reverse reference whose scope must be supplied at SQL compilation.
#[derive(Model)]
#[model(name = "leaf.LabelGrant", table = "leaf_label_grant", scope = label)]
struct LabelGrant {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    label: UuidRef<Label>,
}

projection!(Headline for Entry { title });
schema!(EntryCard for Entry, fields(id, title), read_only);

async fn same_window(mut scope: impl ReadScope<Entry>, third: Key<Entry>) -> Result<()> {
    let chosen = (3, 1);
    let page = scope.page(chosen).await?;
    assert_eq!((page.page, page.has_next), (3, true));
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0]["title"], "c");
    assert_eq!(scope.load_page(chosen).await?.keys(), &[third]);
    assert_eq!(
        scope.branch().values(|e| e.title).page(chosen).await?.items,
        ["c"]
    );
    let mut fixed = scope.branch().select::<Headline>();
    assert_eq!(fixed.page(chosen).await?.items[0].title, "c");
    let (empty, stats) = measure_queries(fixed.branch().limit(0)).await;
    assert!(empty?.is_empty());
    assert_eq!((stats.fetches, stats.rows_returned), (1, 0));
    assert!(matches!(fixed.page((1, 3)).await, Err(Error::Invalid(_))));
    drop(fixed);
    let groups = scope
        .branch()
        .group_by(|e| e.title)
        .annotate(|e| e.id.count())
        .page(chosen)
        .await?;
    assert_eq!(groups.items, [("c".to_owned(), 1)]);

    let (validation, stats) = measure_queries(async {
        for bad in [(0, 1), (1, 0), (1, 3)] {
            assert!(matches!(scope.page(bad).await, Err(Error::Invalid(_))));
            assert!(matches!(scope.load_page(bad).await, Err(Error::Invalid(_))));
            assert!(matches!(
                scope.branch().values_expr(Entry::TITLE).page(bad).await,
                Err(Error::Invalid(_))
            ));
            assert!(matches!(
                scope.branch().select::<Headline>().page(bad).await,
                Err(Error::Invalid(_))
            ));
            assert!(matches!(
                scope
                    .branch()
                    .group_by_expr(Entry::TITLE)
                    .annotate_expr(Entry::ID.count())
                    .page(bad)
                    .await,
                Err(Error::Invalid(_))
            ));
        }
        let request = PageRequest {
            number: 1,
            size: Some(3),
        };
        scope
            .branch()
            .group_by(|e| e.title)
            .annotate(|e| e.id.count())
            .page(request)
            .await
    })
    .await;
    assert!(matches!(validation, Err(Error::Invalid(_))));
    assert_eq!(stats.statements, 0);
    // A smaller page does not persist or change the registered maximum.
    assert_eq!(scope.page(1).await?.items.len(), 2);
    Ok(())
}

schema!(Caption for Label, fields(title, note), read_only);

#[tokio::test]
async fn join_preserves_missing_hidden_and_nullable_targets_across_pages() -> Result<()> {
    let root = tempfile::tempdir()?;
    let seed = App::new("Labels")
        .model::<Entry>()
        .model::<Label>()
        .model::<LabelGrant>()
        .project(root.path())?;
    seed.migrations().make()?;
    seed.migration_command("apply").await?;
    let app = seed.start().await?;
    let mut writer = app.transaction().await?;
    let mut keys = Vec::new();
    for (title, active) in [("reuse", true), ("denied", false), ("staff", true)] {
        let row = writer
            .insert(vec![
                Label::TITLE.set(title.to_owned()),
                Label::NOTE.set(None),
                Label::ACTIVE.set(active),
            ])
            .await?;
        keys.push(UuidRef::new(row.id));
    }
    let mut ids = Vec::new();
    for (title, label) in [
        ("a", Some(keys[0])),
        ("b", Some(keys[1])),
        ("internal", Some(keys[0])),
        ("c", None),
        ("d", Some(keys[2])),
        ("e", Some(keys[0])),
    ] {
        let row = writer
            .insert(vec![
                Entry::TITLE.set(title.to_owned()),
                Entry::LABEL.set(label),
            ])
            .await?;
        ids.push(row.id);
    }
    writer.commit().await?;
    // Integer and UUID keys use the same lookup shape. Repeated keys still
    // decode non-Clone owned rows, with no per-key round trips.
    let request = vec![keys[2].id(), keys[0].id(), keys[2].id()];
    let (found, stats) = measure_queries(app.scope(Label::get(&request))).await;
    let found = found?;
    assert_eq!((stats.statements, stats.rows_returned), (1, 2));
    assert_eq!(found[0].as_ref().unwrap().title, "staff");
    assert_eq!(found[1].as_ref().unwrap().title, "reuse");
    assert_eq!(found[2].as_ref().unwrap().title, "staff");
    assert_eq!(app.scope(Label::get(keys[0].id())).await?.title, "reuse");
    app.close().await;

    let label = || {
        Resource::<Label>::new()
            .read_as::<Caption>()
            .with_schema(Schema::new().field(Label::TITLE, FieldOptions::new().alias("text")))
    };
    let entries = Resource::<Entry>::new()
        .name("leaf.entries")
        .read_only()
        .api("/entries/")
        .page_size(2)
        .nested(Entry::LABEL, label().narrow(|_| Label::TITLE.ne("staff")))
        .order_by_expr(Entry::TITLE.asc());
    let guarded = Resource::<Entry>::new()
        .name("leaf.guarded")
        .read_only()
        .api("/guarded/")
        .list_as::<EntryCard>()
        .detail_as::<EntryCard>()
        .page_size(2)
        .nested(
            Entry::LABEL,
            label().narrow(|_| Filter::related(LabelGrant::LABEL, Filter::all())),
        )
        .order_by_expr(Entry::TITLE.asc());
    let app = App::new("Labels")
        .model::<LabelGrant>()
        .mount(entries)
        .mount(guarded)
        .project(root.path())?
        .start()
        .await?;
    // The embedded grant cannot resolve outside its scope. Omitting the
    // label from generated JSON must not probe it, even for non-null keys.
    let mut client = app.client();
    let (page, stats) = measure_queries(client.get("/guarded/")).await;
    let page = page?.expect_status(200).json()?;
    assert_eq!((stats.fetches, stats.rows_returned), (1, 3));
    let first = json!({"id": ids[0], "title":"a"});
    assert_eq!(page["items"][0], first);
    let path = format!("/guarded/{}/", ids[0]);
    let (row, stats) = measure_queries(client.get(&path)).await;
    assert_eq!(row?.expect_status(200).json()?, first);
    assert_eq!((stats.fetches, stats.rows_returned), (1, 1));
    let mut tx = app.snapshot().await?;
    let mut entries = tx.resource::<Entry>("leaf.entries")?;
    same_window(entries.branch(), ids[3]).await?;
    let visible = json!({"text":"reuse", "note":null});
    for (number, expected) in [
        (1, vec![("a", &visible), ("b", &Value::Null)]),
        (2, vec![("c", &Value::Null), ("d", &Value::Null)]),
        (3, vec![("e", &visible)]),
    ] {
        let (page, stats) = measure_queries(entries.page(number)).await;
        let page = page?;
        assert_eq!(page.page, number);
        assert_eq!(page.has_next, number < 3);
        assert_eq!(page.items.len(), expected.len());
        assert_eq!(
            (stats.fetches, stats.rows_returned),
            (1, if page.has_next { 3 } else { 1 })
        );
        for (row, (title, label)) in page.items.iter().zip(expected) {
            assert_eq!(row["title"], title);
            assert_eq!(row.get("label"), Some(label));
        }
    }
    let (exact, stats) = measure_queries(entries.branch().offset(3).limit(2).all()).await;
    let exact = exact?;
    assert_eq!((stats.fetches, stats.rows_returned), (1, 2));
    assert_eq!(exact[0]["title"], "d");
    assert_eq!(exact[0].get("label"), Some(&Value::Null));
    assert_eq!(exact[1].get("label"), Some(&visible));
    let batch = entries.get(&ids).await?;
    assert!(batch[2].is_none());
    for (id, expected) in ids.iter().copied().zip(batch) {
        let (row, stats) = measure_queries(entries.get(id)).await;
        assert_eq!(stats.fetches, 1);
        match expected {
            Some(item) => assert_eq!(row?, item),
            None => assert!(matches!(row, Err(Error::NotFound))),
        }
    }
    drop(entries);
    deferred_grant(&mut tx, &ids).await?;
    tx.commit().await?;
    app.close().await;
    Ok(())
}

async fn deferred_grant(tx: &mut Transaction, ids: &[Key<Entry>]) -> Result<()> {
    let mut guarded = tx.resource::<Entry>("leaf.guarded")?;
    // Generated HTTP response settings do not narrow independent reports.
    let (titles, stats) =
        measure_queries(guarded.branch().select::<Headline>().get([ids[0], ids[2]])).await;
    let titles = titles?;
    assert_eq!(titles[0].as_ref().unwrap().title, "a");
    assert!(titles[1].is_none());
    assert_eq!((stats.fetches, stats.rows_returned), (1, 1));
    let missing = Key::<Entry>::new(999)?;
    let empty = guarded.refine(Entry::TITLE.eq("internal")).page(1).await?;
    assert!(empty.items.is_empty() && !empty.has_next);
    for id in [missing, ids[2]] {
        assert!(matches!(guarded.get(id).await, Err(Error::NotFound)));
    }

    // The third visible parent has no label. A non-null label on the
    // lookahead row is not part of the requested projection.
    let (page, stats) = measure_queries(guarded.page((3, 1))).await;
    let page = page?;
    assert!(page.has_next);
    assert_eq!((stats.fetches, stats.rows_returned), (1, 2));
    let expected = json!({"id": ids[3], "title": "c", "label": null});
    assert_eq!(page.items, [expected.clone()]);
    assert_eq!(guarded.get(ids[3]).await?, expected);
    assert_eq!(
        guarded.branch().offset(2).limit(1).all().await?,
        [expected.clone()]
    );
    assert_eq!(
        guarded.get([ids[3], ids[2], missing]).await?,
        [Some(expected), None, None]
    );

    // This label was visible on the first mount. A real key must still
    // fail closed here, just as the independent batch path does.
    let (row, stats) = measure_queries(guarded.get(ids[0])).await;
    assert!(matches!(row, Err(Error::Forbidden)));
    assert_eq!((stats.fetches, stats.rows_returned), (1, 1));
    assert!(matches!(guarded.page(1).await, Err(Error::Forbidden)));
    assert!(matches!(
        guarded.get_many(&[ids[0]]).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}
