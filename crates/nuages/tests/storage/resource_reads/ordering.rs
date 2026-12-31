//! One storage definition before and after adopting a model order.
use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name = "orders.Entry", table = "default_sort")]
struct Legacy {
    id: Key<Self>,
    title: String,
    position: Option<i64>,
}

#[derive(Model)]
#[model(name="orders.Entry", table="default_sort", ordering = [position.asc().nulls_first(), id])]
#[schema(fields(id, title, position))]
struct Entry {
    id: Key<Self>,
    title: String,
    position: Option<i64>,
}

impl Policy for Entry {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
}

struct Restricted;

impl Policy<Restricted> for Entry {
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|entry, _, fields| {
        if entry.title == "C" {
            fields.hide(Entry::POSITION);
        }
    });
}

schema!(Headline for Entry, fields(id, title), read_only);

#[tokio::test]
async fn existing_rows_inherit_order_until_the_resource_or_request_replaces_it() -> Result<()> {
    let root = tempfile::tempdir()?;
    let base = App::new("Schedule")
        .model::<Legacy>()
        .project(root.path())?;
    base.migrations().make()?;
    base.migration_command("apply").await?;
    let app = base.start().await?;
    let mut tx = app.transaction().await?;
    for (title, position) in [("C", Some(1)), ("A", None), ("B", Some(1))] {
        tx.insert(vec![
            Legacy::TITLE.set(title.into()),
            Legacy::POSITION.set(position),
        ])
        .await?;
    }
    tx.commit().await?;
    app.close().await;

    let schedule = App::new("Schedule")
        .resource(
            Resource::<Entry>::new()
                .name("orders.schedule")
                .api("/schedule/")
                .read_only()
                .sortable(Entry::TITLE)
                .page_size(2),
        )
        .resource(
            Resource::<Entry>::new()
                .name("orders.alternate")
                .api("/alternate/")
                .read_as::<Headline>()
                .order_by(|e| e.id.asc()),
        )
        .project(root.path())?;
    assert!(schedule.migrations().make()?.is_none());
    let app = schedule.start().await?;
    let values = app.scope(Entry::values(|e| e.title).all()).await?;
    assert_eq!(values, ["A", "B", "C"]);
    let mut client = app.client();
    for (url, first) in [
        ("/schedule/", "A"),
        ("/schedule/?sort=-title", "C"),
        ("/schedule/?page=2", "C"),
        ("/alternate/", "C"),
    ] {
        let rows = client.get(url).await?.expect_status(200).json()?;
        assert_eq!(rows["items"][0]["title"], json!(first));
    }

    let mut tx = app.snapshot().await?;
    let key = CursorKey::generate()?;
    let mut feed = tx.resource::<Entry>("orders.schedule")?;
    let start = feed.cursor_page(&key, None).await?;
    assert_eq!(start.items[0]["title"], "A");
    assert_eq!(start.items[1]["title"], "B");
    let next = start.next.unwrap();
    let mut changed = feed.branch().order_by(|e| e.id.asc());
    assert!(matches!(
        changed.cursor_page(&key, Some(&next)).await,
        Err(Error::Invalid("cursor"))
    ));
    let mut reset = changed.clear_ordering();
    let end = reset.cursor_page(&key, Some(&next)).await?;
    assert_eq!(end.items[0]["title"], "C");
    assert!(end.next.is_none());
    tx.commit().await?;
    app.close().await;

    // Keep one policy site per model. Reopen the same rows with an
    // actor-dependent mask and a configured order that uses that field.
    let protected = App::new("Schedule")
        .resource(
            Resource::<Entry, Restricted>::new()
                .name("orders.restricted")
                .api("/restricted/")
                .read_only()
                .order_by(|e| e.position.asc()),
        )
        .project(root.path())?;
    assert!(protected.migrations().make()?.is_none());
    let app = protected.start().await?;
    let mut client = app.client();
    let detail = client
        .get("/restricted/1/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(detail, json!({"id":"1","title":"C"}));
    let mut tx = app.snapshot().await?;
    let mut restricted = tx.resource_for::<Entry, Restricted>("orders.restricted")?;
    let id = Key::<Entry>::new(1)?;
    assert_eq!(restricted.count().await?, 2);
    assert_eq!(restricted.get(id).await?, detail);
    assert_eq!(
        restricted.get([id, Key::new(42)?, id]).await?,
        [Some(detail.clone()), None, Some(detail)]
    );
    // Explicit inputs still restrict the same keys, even if the column
    // happens to be the list's registered sort key too.
    let mut sorted = restricted.branch().order_by(|e| e.position.asc());
    assert!(matches!(sorted.get(id).await, Err(Error::NotFound)));
    assert_eq!(sorted.get_many(&[id]).await?, [None]);
    let mut matching = restricted.branch().filter(|e| e.position.eq(Some(1)));
    assert!(matches!(matching.get(id).await, Err(Error::NotFound)));
    assert_eq!(matching.get([id]).await?, [None]);
    assert_eq!(restricted.count().await?, 2);
    tx.commit().await?;
    app.close().await;
    Ok(())
}

#[test]
fn hidden_model_order_needs_an_explicit_public_replacement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let list = Resource::<Entry>::new()
        .name("orders.hidden")
        .api("/hidden/")
        .read_as::<Headline>();
    assert!(matches!(
        App::new("Schedule").resource(list).project(dir.path()),
        Err(Error::Schema(reason)) if reason.contains("position")
    ));
    #[derive(Model)]
    #[model(name="orders.Masked", table="masked_entries", ordering = [priority])]
    #[schema(fields(id, priority, visible))]
    struct Masked {
        id: Key<Self>,
        priority: i64,
        visible: bool,
    }
    impl Policy for Masked {
        const FIELD_MASKS: &'static [FieldMask<Self>] =
            &[Self::PRIORITY.visible_when(Self::VISIBLE)];
    }
    let masked = || Resource::<Masked>::new().api("/masked/").read_only();
    assert!(matches!(
        App::new("Schedule").resource(masked()).project(dir.path()),
        Err(Error::Schema(reason)) if reason.contains("priority")
    ));
    for declared in [
        masked().order_by(|item| item.priority),
        masked().order_by(|item| (item.visible, item.priority.asc())),
    ] {
        assert!(matches!(
            App::new("Schedule").resource(declared).project(dir.path()),
            Err(Error::Schema(reason)) if reason.contains("priority")
        ));
    }
    App::new("Schedule")
        .resource(masked().order_by(|item| item.id))
        .project(dir.path())?;
    Ok(())
}

struct Guest;
impl Policy<Guest> for Entry {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut access = FieldAccess::schema();
        access.hide(Self::POSITION);
        access
    }
}

projection!(Title for Entry { title });

async fn by_key(mut view: ListView<Entry, Guest>) -> Result<Response> {
    let id = Key::new(1)?;
    let expected = view.get(id).await?.clone();
    let entries = view.objects();
    assert_eq!(entries.get(id).await?, expected);
    assert_eq!(entries.get([id]).await?, [Some(expected.clone())]);
    assert_eq!(entries.branch().values(|e| e.title).get(id).await?, "Book");
    assert_eq!(
        entries.branch().select::<Title>().get(id).await?.title,
        "Book"
    );
    assert!(matches!(entries.first().await, Err(Error::Forbidden)));
    view.json(Page {
        items: vec![expected],
        page: 1,
        has_next: false,
    })
}

#[tokio::test]
async fn a_list_only_sort_hidden_from_the_actor_does_not_hide_the_detail() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = App::new("Catalog")
        .resource(
            Resource::<Entry, Guest>::new()
                .name("orders.guest")
                .read_only()
                .api("/guest/")
                .view(Route::list("single", "/by-key/", by_key).public())
                .order_by(|e| e.position),
        )
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let id = app
        .scope(Entry::create([
            Entry::TITLE.set("Book".into()),
            Entry::POSITION.set(Some(8)),
        ]))
        .await?
        .id;
    let expected = json!({"id":id.to_string(),"title":"Book"});
    let mut client = app.client();
    assert_eq!(
        client.get("/guest/1/").await?.expect_status(200).json()?,
        expected
    );
    let page = client.get("/by-key/").await?.expect_status(200).json()?;
    assert_eq!(
        page,
        json!({"items":[expected], "page":1, "has_next":false})
    );
    let mut tx = app.snapshot().await?;
    let mut entries = tx.resource_for::<Entry, Guest>("orders.guest")?;
    assert_eq!(entries.get(id).await?, expected);
    assert_eq!(entries.get([id]).await?, [Some(expected)]);
    assert!(entries.get([]).await?.is_empty());
    assert_eq!(entries.branch().values(|e| e.title).get(id).await?, "Book");
    let mut titles = entries.branch().select::<Title>();
    assert_eq!(titles.get(id).await?.title, "Book");
    assert_eq!(titles.get([id]).await?[0].as_ref().unwrap().title, "Book");
    assert!(matches!(entries.first().await, Err(Error::Forbidden)));
    assert!(matches!(
        entries.branch().order_by(|e| e.position).get(id).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        entries
            .branch()
            .filter(|e| e.position.eq(Some(8)))
            .get([])
            .await,
        Err(Error::Forbidden)
    ));
    tx.commit().await?;
    app.close().await;
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn staff_column_selection_does_not_hide_the_default_sort_from_the_row_rule() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = App::new("Catalog")
        .accounts(Accounts::username())
        .resource(
            Resource::<Entry, Restricted>::new()
                .name("orders.staff")
                .read_only()
                .order_by(|e| e.id)
                .admin(Admin::at("/desk/").column(Entry::TITLE)),
        )
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    app.scope(Entry::create([
        Entry::TITLE.set("C".into()),
        Entry::POSITION.set(Some(1)),
    ]))
    .await?;
    let user = app.test_user("staff").await?;
    app.auth()?.set_staff(user.id(), true).await?;
    let mut report = user.snapshot().await?;
    let mut entries = report.resource_for::<Entry, Restricted>("orders.staff")?;
    let only = json!({"title":"C"});
    assert_eq!(entries.count().await?, 1);
    assert_eq!(entries.page(1).await?.items, [only.clone()]);
    assert_eq!(entries.first().await?, Some(only.clone()));
    assert_eq!(entries.one().await?, only);
    assert!(matches!(
        entries.get(Key::new(1)?).await,
        Err(Error::Forbidden)
    ));
    report.commit().await?;
    app.close().await;
    Ok(())
}
