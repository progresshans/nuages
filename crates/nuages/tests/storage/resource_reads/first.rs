//! A projected first row must not expand a second one's relationships
//! or read hidden columns to determine which row comes first.
use nuages::{data::measure_queries, prelude::*};
use serde_json::json;

#[derive(Model)]
#[model(name = "index.Section", table = "index_section")]
#[schema(fields(id, name))]
struct Section {
    id: Key<Self>,
    name: String,
    published: bool,
}

#[derive(Model)]
#[model(name = "index.Entry", table = "index_entry")]
#[schema(fields(id, title, position, section(read_only)))]
struct Entry {
    id: Key<Self>,
    title: String,
    position: Option<i64>,
    #[column(on_delete = Restrict)]
    section: Option<Ref<Section>>,
}

impl Policy for Section {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    const FIELD_MASKS: &'static [FieldMask<Self>] = &[Self::ID.visible_when(Self::PUBLISHED)];
}

impl Policy for Entry {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
}

// A mounted schema must declare its id. An actor may still be denied
// that field, including when a requested output omits it.
#[derive(Model)]
#[model(name = "index.Tag", table = "index_tag")]
#[schema(fields(id, label))]
struct Tag {
    id: Key<Self>,
    label: String,
}

impl Policy for Tag {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        fields.hide(Self::ID);
        fields
    }
}

projection!(TagLabel for Tag { label });
projection!(Title for Entry { title });

schema!(Card for Entry, fields(id, title, position), read_only);
projection!(#[projection(read)] Label for Section { name });

#[tokio::test]
async fn first_preserves_aliases_and_null_order_without_relation_lookahead() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let initial = App::new("Index")
        .model::<Section>()
        .model::<Tag>()
        .model::<Entry>()
        .project(dir.path())?;
    initial.migrations().make()?;
    initial.migration_command("apply").await?;
    let app = initial.start().await?;
    let mut write = app.transaction().await?;
    let shelf = write
        .insert(vec![
            Section::NAME.set("Poetry".into()),
            Section::PUBLISHED.set(true),
        ])
        .await?;
    let private = write
        .insert(vec![
            Section::NAME.set("Archive".into()),
            Section::PUBLISHED.set(false),
        ])
        .await?;
    let draft = write
        .insert(vec![
            Entry::TITLE.set("Draft".into()),
            Entry::POSITION.set(None),
            Entry::SECTION.set(None),
        ])
        .await?;
    let book = write
        .insert(vec![
            Entry::TITLE.set("Selected".into()),
            Entry::POSITION.set(Some(2)),
            Entry::SECTION.set(Some(Ref::new(shelf.id))),
        ])
        .await?;
    write.commit().await?;
    app.close().await;

    let cards = Resource::<Entry>::new()
        .name("index.cards")
        .api("/cards/")
        .page_size(1)
        .read_as::<Card>()
        .with_schema(Schema::new().field(Entry::TITLE, FieldOptions::new().alias("caption")))
        .order_by_expr(Entry::POSITION.asc().nulls_last());
    let details = Resource::<Entry>::new()
        .api("/details/")
        .read_only()
        .nested(
            Entry::SECTION,
            Resource::<Section>::new().read_as::<Label>(),
        );
    let project = App::new("Index")
        .mount(cards)
        .mount(details)
        .mount(
            Resource::<Section>::new()
                .name("index.public")
                .api("/public/")
                .read_only()
                .page_size(1),
        )
        .mount(
            Resource::<Tag>::new()
                .name("index.labels")
                .read_only()
                .api("/labels/"),
        )
        .project(dir.path())?;
    let app = project.start().await?;
    let mut read = app.snapshot().await?;
    let (first, stats) = measure_queries(read.resource::<Entry>("index.cards")?.first()).await;
    assert_eq!(
        first?,
        Some(json!({"id":book.id,"caption":"Selected","position":"2"}))
    );
    assert_eq!((stats.fetches, stats.rows_returned), (1, 1));

    let key = CursorKey::new([7; 32]);
    {
        // A typed result need not return the key, but a positional match
        // must obey the same key visibility as the JSON lookup.
        let ids = [private.id, shelf.id, Key::new(999)?, shelf.id];
        let mut public = read.resource::<Section>("index.public")?;
        let projected = public.get_many(&ids).await?;
        let mut labels = public.select::<Label>();
        let (scan, stats) = measure_queries(labels.get(&ids)).await;
        let results = scan?;
        let scan = results
            .iter()
            .map(|v| v.as_ref().map(|row| row.name.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(scan, [None, Some("Poetry"), None, Some("Poetry")]);
        assert_eq!((stats.statements, stats.rows_returned), (1, 1));
        for (slot, value) in scan.iter().zip(projected) {
            assert_eq!(
                slot.as_deref(),
                value.as_ref().map(|v| v["name"].as_str().unwrap())
            );
        }
        assert!(matches!(labels.get(private.id).await, Err(Error::NotFound)));
        assert!(matches!(
            labels.cursor_page(&key, None).await,
            Err(Error::Invalid(_))
        ));
        // Sort by an allowed column so a hidden default ID order cannot
        // mask an accidental key read. The table is deliberately empty.
        let mut tags = read
            .resource::<Tag>("index.labels")?
            .order_by(|t| t.label.asc());
        let (empty, stats) = measure_queries(tags.branch().select::<TagLabel>().page(1)).await;
        assert!(empty?.items.is_empty());
        assert_eq!((stats.fetches, stats.rows_returned), (1, 0));
        let (blocked, stats) = measure_queries(tags.branch().values_expr(Tag::ID).limit(0)).await;
        assert!(matches!(blocked, Err(Error::Forbidden)));
        assert_eq!(stats.statements, 0);
        let (blocked, stats) =
            measure_queries(tags.branch().values(|tag| tag.label).get(Key::new(1)?)).await;
        assert!(matches!(blocked, Err(Error::Forbidden)));
        assert_eq!(stats.statements, 0);
        let (blocked, stats) = measure_queries(tags.branch().values(|tag| tag.label).get([])).await;
        assert!(matches!(blocked, Err(Error::Forbidden)));
        assert_eq!(stats.statements, 0);
        let mut no_keys = tags.select::<TagLabel>();
        let (blocked, stats) = measure_queries(no_keys.get([])).await;
        assert!(matches!(blocked, Err(Error::Forbidden)));
        assert_eq!(stats.statements, 0);
        let (blocked, stats) = measure_queries(no_keys.cursor_page(&key, None)).await;
        assert!(matches!(blocked, Err(Error::Forbidden)));
        assert_eq!(stats.statements, 0);
    }
    let mut titles = read.resource::<Entry>("index.cards")?.select::<Title>();
    let (first, stats) = measure_queries(titles.first()).await;
    assert_eq!(first?.unwrap().title, "Selected");
    assert_eq!((stats.statements, stats.rows_returned), (1, 1));
    assert_eq!(titles.get(draft.id).await?.title, "Draft");
    assert!(matches!(titles.one().await, Err(Error::MultipleObjects)));
    let first = titles.cursor_page(&key, None).await?;
    assert_eq!(first.items[0].title, "Selected");
    assert!(first.next.is_some());
    let last = titles.cursor_page(&key, first.next.as_deref()).await?;
    assert_eq!(last.items[0].title, "Draft");
    assert!(last.next.is_none());
    assert!(matches!(
        titles
            .order_by(|e| e.title)
            .cursor_page(&key, first.next.as_deref())
            .await,
        Err(Error::Invalid(_))
    ));
    let mut source = read.resource::<Entry>("index.cards")?.select::<Title>();
    let mut trimmed = source.refine(Entry::POSITION.is_null());
    assert!(matches!(trimmed.get(book.id).await, Err(Error::NotFound)));
    assert_eq!(trimmed.one().await?.title, "Draft");
    drop(trimmed);
    let (too_many, stats) = measure_queries(source.branch().limit(2).all()).await;
    assert!(matches!(too_many, Err(Error::Invalid(_))));
    assert_eq!(stats.statements, 0);
    assert!(matches!(
        source.branch().offset(1).all().await,
        Err(Error::Invalid(_))
    ));
    let range = source.limit(1).offset(1).all().await?;
    assert_eq!(range[0].title, "Draft");
    let (bad, stats) = measure_queries(
        read.resource::<Entry>(Entry::NAME)?
            .select::<Title>()
            .order_by_expr(Entry::POSITION.asc().nulls_last())
            .cursor_page(&key, first.next.as_deref()),
    )
    .await;
    assert!(matches!(bad, Err(Error::Invalid(_))));
    assert_eq!(stats.statements, 0);

    let mut ordered = read
        .resource::<Entry>(Entry::NAME)?
        .order_by_expr(Entry::POSITION.desc().nulls_first());
    let (duplicate, stats) = measure_queries(ordered.one()).await;
    assert!(matches!(duplicate, Err(Error::MultipleObjects)));
    assert_eq!((stats.fetches, stats.rows_returned), (1, 2));
    let (single, stats) =
        measure_queries(ordered.refine(Entry::POSITION.is_not_null()).one()).await;
    assert_eq!(single?["section"], json!({"name":"Poetry"}));
    assert_eq!((stats.fetches, stats.rows_returned), (2, 2));
    let (row, stats) = measure_queries(ordered.first()).await;
    assert_eq!(
        row?,
        Some(json!({"id":draft.id,"title":"Draft","position":null,"section":null}))
    );
    assert_eq!((stats.fetches, stats.rows_returned), (1, 1));
    let (missing, stats) = measure_queries(ordered.refine(Filter::none()).first()).await;
    assert!(missing?.is_none());
    assert_eq!(stats.rows_returned, 0);

    let (row, stats) = measure_queries(ordered.refine(Entry::POSITION.is_not_null()).first()).await;
    assert_eq!(row?.unwrap()["section"], json!({"name":"Poetry"}));
    assert_eq!((stats.fetches, stats.rows_returned), (2, 2));
    read.commit().await?;
    app.close().await;
    Ok(())
}
