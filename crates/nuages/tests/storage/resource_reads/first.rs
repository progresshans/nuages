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
}

impl Policy for Entry {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
}

projection!(Title for Entry { title });

schema!(Card for Entry, fields(id, title, position), read_only);
schema!(Label for Section, fields(name), read_only);

#[tokio::test]
async fn first_preserves_aliases_and_null_order_without_relation_lookahead() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let initial = App::new("Index")
        .model::<Section>()
        .model::<Entry>()
        .project(dir.path())?;
    initial.migrations().make()?;
    initial.migration_command("apply").await?;
    let app = initial.start().await?;
    let mut write = app.transaction().await?;
    let shelf = write
        .insert(vec![Section::NAME.set("Poetry".into())])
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
        .order_by(Entry::POSITION.asc().nulls_last());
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
            .desc(|e| e.title)
            .cursor_page(&key, first.next.as_deref())
            .await,
        Err(Error::Invalid(_))
    ));
    let mut source = read.resource::<Entry>("index.cards")?.select::<Title>();
    let mut trimmed = source.refine(Entry::POSITION.is_null());
    assert!(matches!(trimmed.get(book.id).await, Err(Error::NotFound)));
    assert_eq!(trimmed.one().await?.title, "Draft");
    drop(trimmed);
    let (too_many, stats) = measure_queries(source.refine(Filter::all()).limit(2).all()).await;
    assert!(matches!(too_many, Err(Error::Invalid(_))));
    assert_eq!(stats.statements, 0);
    assert!(matches!(
        source.refine(Filter::all()).offset(1).all().await,
        Err(Error::Invalid(_))
    ));
    let range = source.limit(1).offset(1).all().await?;
    assert_eq!(range[0].title, "Draft");
    let (bad, stats) = measure_queries(
        read.resource::<Entry>(Entry::NAME)?
            .select::<Title>()
            .order_by(Entry::POSITION.asc().nulls_last())
            .cursor_page(&key, first.next.as_deref()),
    )
    .await;
    assert!(matches!(bad, Err(Error::Invalid(_))));
    assert_eq!(stats.statements, 0);

    let mut ordered = read
        .resource::<Entry>(Entry::NAME)?
        .order_by(Entry::POSITION.desc().nulls_first());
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
