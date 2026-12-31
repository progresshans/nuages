use nuages::{
    data::{Entity, Migrations},
    prelude::*,
};

#[derive(Model)]
#[model(name = "archive.Folder", table = "archive_folder",
    many_to_many(labels = Label), many_to_many(related = Self))]
struct Folder {
    id: Key<Self>,
    name: String,
}

#[derive(Model)]
#[model(name = "archive.Label", table = "archive_label")]
#[schema(fields(id, name))]
struct Label {
    #[column(native)]
    id: UuidKey<Self>,
    name: String,
}

impl Policy for Label {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::none()
    }
}

pub(super) fn register(app: App) -> App {
    app.model::<Folder>().model::<Label>()
}

#[cfg(feature = "sqlite")]
#[test]
fn offline_and_runtime_registries_agree_on_links_and_permissions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("plans");
    let offline = Migrations::new(&path).model::<Folder>().model::<Label>();
    let planned = offline.preview()?.unwrap().changes;
    assert_eq!(planned.len(), 4);
    let project = register(App::new("Archive")).project(root.path())?;
    assert_eq!(project.migrations().preview()?.unwrap().changes, planned);
    assert_eq!(FolderLabelsLink::TABLE, "archive_folder_labels");
    assert!(project.has_direct_access::<FolderLabelsLink>());
    let restricted = App::new("Archive")
        .model::<Folder>()
        .mount(Resource::<Label>::new().api("/labels/").read_only())
        .project(root.path())?;
    assert!(!restricted.has_direct_access::<FolderLabelsLink>());
    assert!(restricted.has_direct_access::<FolderRelatedLink>());
    assert!(
        App::new("Archive")
            .model::<Folder>()
            .project(root.path())
            .is_err()
    );
    Ok(())
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let folder = tx.insert(vec![Folder::NAME.set("First".into())]).await?.id;
    let other = tx.insert(vec![Folder::NAME.set("Second".into())]).await?.id;
    let a = tx.insert(vec![Label::NAME.set("A".into())]).await?.id;
    let b = tx.insert(vec![Label::NAME.set("B".into())]).await?.id;
    let mut labels = Folder::LABELS.edit(&mut tx, folder)?;
    assert_eq!(labels.add(&[a, b, a]).await?.added, 2);
    assert_eq!(labels.replace(&[a]).await?.removed, 1);
    Folder::LABELS
        .reverse()
        .edit(&mut tx, a)?
        .add(&[other])
        .await?;
    Folder::RELATED.edit(&mut tx, folder)?.add(&[other]).await?;
    assert_eq!(
        tx.count(&Folder::filter(|f| f.labels.name.eq("A"))).await?,
        2
    );
    assert_eq!(
        tx.one(&Folder::filter(|f| f.related.name.eq("Second")))
            .await?
            .id,
        folder
    );
    tx.commit().await?;
    let loaded = app.scope(Folder::with(|f| f.labels).get(folder)).await?;
    assert_eq!(loaded.labels.len(), 1);
    assert_eq!(loaded.labels[0].id, a);

    let mut tx = app.transaction().await?;
    let duplicate = tx
        .insert(vec![
            FolderLabelsLink::SOURCE.set(Ref::new(folder)),
            FolderLabelsLink::TARGET.set(UuidRef::new(a)),
        ])
        .await;
    assert!(matches!(duplicate, Err(Error::Duplicate)));
    tx.rollback().await?;
    let mut tx = app.transaction().await?;
    tx.delete(&Folder::query(), folder, None).await?;
    assert_eq!(tx.count(&Folder::RELATED.links()).await?, 0);
    assert_eq!(tx.count(&Folder::LABELS.links()).await?, 1);
    assert_eq!(tx.count(&Label::query()).await?, 2);
    tx.delete(&Label::query(), a, None).await?;
    assert_eq!(tx.count(&Folder::LABELS.links()).await?, 0);
    assert_eq!(tx.count(&Folder::query()).await?, 1);
    tx.commit().await
}
