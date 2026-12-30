//! A storage-only consumer needs the application facade and no database driver.
use cloud::{data::Model as Record, prelude::*};
use nuages as cloud;
use tempfile::tempdir;

#[derive(Record)]
#[model(name = "catalog.Tag", table = "catalog_tag", crate = "cloud")]
struct Tag {
    id: Key<Tag>,
    #[column(unique, max_len = 60)]
    name: String,
}

#[derive(Model)]
#[model(name = "catalog.Link", table = "catalog_link")]
struct Link {
    id: Key<Link>,
    #[column(on_delete=Restrict)]
    tag: Ref<Tag>,
}

async fn duplicate(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    for _ in 0..2 {
        tx.insert::<Tag>(vec![Tag::NAME.set("already used".into())])
            .await?;
    }
    tx.commit().await
}

#[tokio::test]
async fn one_application_connection_for_typed_crud_and_rollback() -> Result<()> {
    let root = tempdir()?;
    let project = App::new("Catalog")
        .connections(1)
        .model::<Tag>()
        .model::<Link>()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    assert!(matches!(duplicate(&app).await, Err(Error::Duplicate)));
    let all = QuerySet::<Tag>::new(Filter::all()).order_by_expr(Tag::ID.desc());
    let mut tx = app.transaction().await?;
    assert!(!tx.exists(&all).await?);
    let tag = tx
        .insert::<Tag>(
            TagCreate {
                name: "news".into(),
            }
            .into_assignments(),
        )
        .await?;
    let link = tx
        .insert::<Link>(vec![Link::TAG.set(Ref::new(tag.id))])
        .await?;
    let linked = all
        .clone()
        .filter_expr(Filter::related(Link::TAG, Filter::all()));
    assert_eq!(tx.keys(&linked).await?, vec![tag.id]);
    assert_eq!(tx.get(&all, tag.id).await?.name, "news");
    assert_eq!(tx.page(&all, 1, 10).await?.items[0].id, tag.id);
    let patch = TagPatch {
        name: Change::Set("events".into()),
    };
    tx.update(&all, tag.id, None, patch.into_assignments())
        .await?;
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    assert_eq!(tx.one(&linked).await?.name, "events");
    let links = QuerySet::<Link>::new(Filter::all());
    tx.delete(&links, link.id, None).await?;
    tx.delete(&all, tag.id, None).await?;
    assert_eq!(tx.count(&all).await?, 0);
    tx.rollback().await?;
    app.close().await;

    let restarted = project.start().await?;
    let mut tx = restarted.transaction().await?;
    assert_eq!(tx.first(&linked).await?.unwrap().id, tag.id);
    assert_eq!(tx.all(&links).await?.len(), 1);
    tx.commit().await?;
    restarted.close().await;
    Ok(())
}

#[derive(Model)]
#[model(name = "catalog.Resource", table = "catalog_resource")]
#[schema(fields(id))]
struct Mounted {
    id: Key<Mounted>,
    #[column(on_delete=Restrict)]
    link: Ref<Link>,
}

impl Policy for Mounted {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::none()
    }
}

#[derive(Model)]
#[model(name="catalog.Log",table="catalog_log",audit=Required)]
struct Audited {
    id: Key<Audited>,
    text: String,
}

#[derive(Model)]
#[model(name = "catalog.Shadow", table = "catalog_resource")]
struct Shadow {
    id: Key<Shadow>,
}

#[tokio::test]
async fn direct_storage_rejects_unregistered_mounted_and_audited_types_even_in_subqueries()
-> Result<()> {
    let root = tempdir()?;
    let resource = Resource::<Mounted>::new().api("/entries/").read_only();
    let project = App::new("Catalog")
        .model::<Tag>()
        .model::<Link>()
        .model::<Audited>()
        .model::<Mounted>()
        .mount(resource)
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    assert!(matches!(
        tx.count(&QuerySet::<Mounted>::new(Filter::all())).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.exists(&QuerySet::<Shadow>::new(Filter::all())).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.insert::<Audited>(vec![Audited::TEXT.set("no".into())])
            .await,
        Err(Error::Forbidden)
    ));
    let probe = Filter::related(Link::TAG, Filter::related(Mounted::LINK, Filter::all()));
    assert!(matches!(
        tx.exists(&Tag::query().exclude_expr(probe.clone())).await,
        Err(Error::Forbidden)
    ));
    let nested = QuerySet::<Tag>::new(Filter::all()).filter_expr(Filter::none().or(!probe));
    assert!(matches!(tx.exists(&nested).await, Err(Error::Forbidden)));
    tx.rollback().await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn authenticated_safe_methods_never_grant_a_service_write() -> Result<()> {
    use serde_json::json;

    let dir = tempfile::Builder::new().rand_bytes(24).tempdir()?;
    let project = App::new("Read boundary")
        .model::<Tag>()
        .commands()
        .accounts(Accounts::username())
        .route(Route::get(
            "tags.read",
            "/tags/{id}/",
            || json!({"type":"string"}),
            |ctx| async move {
                let mut cmd = ctx.command().await?;
                let id = ctx.path_key::<Tag>("id")?;
                let value = cmd.get(&QuerySet::new(Filter::all()), id).await?;
                assert!(cmd.is_read_only());
                assert!(matches!(
                    cmd.record(id, "test.note", &[], 1, true).await,
                    Err(Error::Forbidden)
                ));
                assert!(matches!(
                    cmd.insert::<Tag>(vec![Tag::NAME.set("unexpected".into())])
                        .await,
                    Err(Error::Forbidden)
                ));
                cmd.commit().await?;
                ctx.json(value.name)
            },
        ))
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = dir.path().file_name().unwrap().to_str().unwrap();
    app.auth()?.create_user("viewer", password).await?;
    let mut tx = app.transaction().await?;
    let tg = tx
        .insert::<Tag>(vec![Tag::NAME.set("visible".into())])
        .await?;
    tx.commit().await?;

    let mut client = app.client();
    let path = format!("/tags/{}/", tg.id);
    client.get(&path).await?.expect_status(401);
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"viewer","password":password}),
        )
        .await?
        .expect_status(200);
    assert_eq!(
        client.get(&path).await?.expect_status(200).json()?,
        "visible"
    );
    assert!(
        client
            .raw("HEAD", &path, &[], &[])
            .await?
            .expect_status(200)
            .bytes()
            .is_empty()
    );
    assert!(app.audit("catalog.Tag", tg.id.get()).await?.is_empty());
    let mut tx = app.transaction().await?;
    assert_eq!(tx.count(&QuerySet::<Tag>::new(Filter::all())).await?, 1);
    tx.rollback().await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn readiness_observes_pool_starvation_and_recovers_without_opening_a_session() -> Result<()> {
    use std::time::Duration;
    let dir = tempdir()?;
    let project = App::new("Catalog")
        .connections(1)
        .accounts(Accounts::username())
        .model::<Tag>()
        .health_checks("/ops/", Duration::from_millis(250))
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut probe = app.client();
    let counters = app.metrics();

    let held = app.transaction().await?;
    let before = counters.database_snapshot();
    let live = probe.get("/ops/live/").await?.expect_status(204);
    assert!(live.header("set-cookie").is_none());
    let blocked = probe.get("/ops/ready/").await?.expect_status(503);
    assert_eq!(blocked.json()?["code"], "unavailable");
    assert!(blocked.header("set-cookie").is_none());
    held.rollback().await?;
    probe
        .raw("HEAD", "/ops/ready/", &[], &[])
        .await?
        .expect_status(204);
    probe.get("/ops/metrics/").await?.expect_status(404);
    let sample = counters.snapshot();
    assert_eq!(
        (sample.responses, sample.client_errors, sample.server_errors),
        (4, 1, 1)
    );
    assert_eq!(sample.in_flight, 0);
    let database = counters.database_snapshot();
    assert_eq!(database.cancelled - before.cancelled, 1);
    assert_eq!(database.pending, 0);
    assert_eq!(database.attempts - before.attempts, 2);
    assert!(database.wait_us > before.wait_us);
    assert!(!sample.draining);
    app.close().await;
    assert!(counters.snapshot().draining);
    probe.get("/ops/ready/").await?.expect_status(503);
    Ok(())
}
