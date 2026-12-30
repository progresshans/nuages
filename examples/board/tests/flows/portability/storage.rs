use nuages::prelude::*;

mod original {
    use super::*;

    #[derive(Model)]
    #[model(name = "catalog.Tag", table = "catalog_tag")]
    pub(super) struct Tag {
        pub id: Key<Tag>,
        #[column(max_len = 60, unique)]
        pub name: String,
    }
}

#[derive(Model)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
pub(super) struct Tag {
    id: Key<Tag>,
    #[column(max_len = 60, unique)]
    name: String,
    slug: Option<String>,
}

#[derive(Model)]
#[model(name = "catalog.Pin", table = "catalog_pin")]
struct Pin {
    id: Key<Pin>,
    #[column(on_delete = Restrict)]
    tag: Option<Ref<Tag>>,
    visible: Option<bool>,
    #[column(default = true)]
    enabled: bool,
}

#[derive(Model)]
#[model(name = "catalog.Link", table = "catalog_link")]
struct Link {
    id: Key<Link>,
    #[column(on_delete = Restrict)]
    tag: Ref<Tag>,
}

pub(super) fn v1(app: App) -> App {
    app.model::<original::Tag>()
}

pub(super) fn v2(app: App) -> App {
    app.model::<Tag>().model::<Pin>().model::<Link>()
}

const NAME: &str = "Café 100%_? 🌦";

pub(super) struct Keys {
    kept: i64,
    removed: i64,
}

pub(super) async fn seed(app: &Application) -> Result<Keys> {
    use original::Tag;
    let mut tx = app.transaction().await?;
    let kept = tx.insert::<Tag>(vec![Tag::NAME.set(NAME.into())]).await?;
    let removed = tx
        .insert::<Tag>(vec![Tag::NAME.set("한🌿".repeat(30))])
        .await?;
    let all = QuerySet::<Tag>::new(Filter::all());
    tx.delete(&all, removed.id, None).await?;
    tx.commit().await?;

    // These names are distinct under the portable equality contract.
    // A duplicate aborts PostgreSQL's transaction, so roll back before reading.
    let mut tx = app.transaction().await?;
    for name in ["café 100%_? 🌦", "Cafe 100%_? 🌦", "Café 100%_? 🌦 "] {
        tx.insert::<Tag>(vec![Tag::NAME.set(name.into())]).await?;
    }
    assert!(matches!(
        tx.insert::<Tag>(vec![Tag::NAME.set(NAME.into())]).await,
        Err(Error::Duplicate)
    ));
    tx.rollback().await?;
    Ok(Keys {
        kept: kept.id.get(),
        removed: removed.id.get(),
    })
}

pub(super) async fn upgrade(app: &Application, keys: Keys) -> Result<Key<Tag>> {
    let all = QuerySet::<Tag>::new(Filter::all());
    let mut tx = app.transaction().await?;
    let kept = tx.one(&all).await?;
    assert_eq!(kept.id.get(), keys.kept);
    assert_eq!(kept.name, NAME);
    assert_eq!(kept.slug, None);
    let add = |name: &str| vec![Tag::NAME.set(name.into()), Tag::SLUG.set(None)];
    let first = tx.insert::<Tag>(add("Cafe 100xx?")).await?;
    assert!(first.id.get() > keys.removed);
    let second = tx.insert::<Tag>(add("other")).await?;
    let last = tx.insert::<Tag>(add("last")).await?;

    let unnamed = all.clone().filter_expr(Tag::SLUG.is_null());
    let set = |slug: &str| vec![Tag::SLUG.set(Some(slug.into()))];
    let changed = tx.update(&unnamed, kept.id, None, set("b")).await?;
    assert_eq!(changed.slug.as_deref(), Some("b"));
    assert!(matches!(
        tx.get(&unnamed, kept.id).await,
        Err(Error::NotFound)
    ));
    // On MySQL a no-op still matches the row.
    assert_eq!(tx.update(&all, kept.id, None, set("b")).await?.id, kept.id);
    tx.update(&all, first.id, None, set("a")).await?;
    for (order, ids) in [
        (Tag::SLUG.asc(), [first.id, kept.id, second.id, last.id]),
        (Tag::SLUG.desc(), [kept.id, first.id, second.id, last.id]),
    ] {
        assert_eq!(tx.keys(&all.clone().order_by_expr(order)).await?, ids);
    }
    let page = tx
        .page(&all.clone().order_by(|row| row.slug.asc()), 2, 2)
        .await?;
    assert!(!page.has_next);
    assert_eq!(page.items[0].id, second.id);
    assert_eq!(
        tx.one(&all.clone().filter_expr(Tag::NAME.contains("%_?")))
            .await?
            .id,
        kept.id
    );
    assert!(
        !tx.exists(&all.clone().filter_expr(Tag::NAME.contains("café")))
            .await?
    );

    // An empty INSERT must return server defaults. Then test NULL bindings
    // on both an integer foreign key and a boolean column.
    let pins = QuerySet::<Pin>::new(Filter::all());
    let pin = tx.insert::<Pin>(vec![]).await?;
    assert!(pin.enabled && pin.tag.is_none() && pin.visible.is_none());
    let linked = tx
        .update(
            &pins,
            pin.id,
            None,
            vec![
                Pin::TAG.set(Some(Ref::new(kept.id))),
                Pin::VISIBLE.set(Some(false)),
            ],
        )
        .await?;
    assert_eq!(linked.tag.unwrap().id(), kept.id);
    assert_eq!(linked.visible, Some(false));
    let clear = tx
        .update(
            &pins,
            pin.id,
            None,
            vec![Pin::TAG.set(None), Pin::VISIBLE.set(None)],
        )
        .await?;
    assert!(clear.tag.is_none() && clear.visible.is_none());

    for _ in 0..2 {
        tx.insert::<Link>(vec![Link::TAG.set(Ref::new(kept.id))])
            .await?;
    }
    let parents = all
        .clone()
        .filter_expr(Filter::related(Link::TAG, Filter::all()));
    assert_eq!(tx.keys(&parents).await?, vec![kept.id]);
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    assert!(matches!(
        tx.delete(&all, kept.id, None).await,
        Err(Error::Constraint)
    ));
    tx.rollback().await?;
    Ok(kept.id)
}

pub(super) async fn reopen(app: &Application, id: Key<Tag>) -> Result<()> {
    let mut tx = app.transaction().await?;
    let tags = QuerySet::<Tag>::new(Filter::all());
    assert_eq!(tx.count(&tags).await?, 4);
    assert_eq!(tx.get(&tags, id).await?.slug.as_deref(), Some("b"));
    tx.commit().await
}
