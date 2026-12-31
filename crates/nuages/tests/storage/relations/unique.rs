use nuages::{data::assert_queries, prelude::*};

#[derive(Model)]
#[model(name = "directory.Member", table = "member_identity",
        has_one(profile = Profile::OWNER), has_one(notes = Notes::OWNER))]
struct Member {
    #[column(native)]
    id: UuidKey<Self>,
    name: String,
}

type Owner = OneToOne<Member>;
#[derive(Model)]
#[model(name = "directory.Profile", table = "member_profile")]
struct Profile {
    id: Key<Self>,
    #[column(on_delete = Cascade, native)]
    owner: Owner,
    visible: bool,
    alias: Option<String>,
}

#[derive(Model)]
#[model(name = "directory.Notes", table = "member_notes", audit = Required)]
struct Notes {
    id: Key<Self>,
    #[column(on_delete = Restrict, native)]
    owner: OneToOne<Member>,
    content: String,
}

#[derive(Model)]
#[model(name = "directory.Edition", table = "member_edition",
        has_one(next = Self::PREVIOUS))]
struct Edition {
    id: Key<Self>,
    #[column(on_delete = SetNull)]
    previous: Option<OneToOne<Self>>,
    title: String,
}

pub(super) fn register(app: App) -> App {
    app.model::<Member>()
        .model::<Profile>()
        .model::<Notes>()
        .model::<Edition>()
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let pat = tx.insert(vec![Member::NAME.set("Pat".into())]).await?.id;
    let lee = tx.insert(vec![Member::NAME.set("Lee".into())]).await?.id;
    let attributes = || {
        vec![
            Profile::OWNER.set(OneToOne::new(pat)),
            Profile::VISIBLE.set(true),
            Profile::ALIAS.set(None),
        ]
    };
    let profile = tx.insert(attributes()).await?;
    assert_eq!(profile.owner.id(), pat);
    tx.commit().await?;
    let mut tx = app.transaction().await?;
    assert!(matches!(
        tx.insert(attributes()).await,
        Err(Error::Duplicate)
    ));
    tx.rollback().await?;
    app.scope(async {
        let query = Member::order_by(|m| m.name.asc());
        let joined = assert_queries(1, query.clone().with(|m| m.profile).all()).await?;
        assert!(joined[0].profile.is_none());
        assert_eq!(joined[1].profile.as_ref().unwrap().id, profile.id);
        let batch = assert_queries(2, query.prefetch(|m| m.profile).all()).await?;
        assert!(batch[0].profile.is_none());
        assert_eq!(batch[1].profile.as_ref().unwrap().id, profile.id);
        let filtered = Member::with(|m| m.profile.query(Profile::filter(|p| !p.visible)));
        assert!(filtered.get(pat).await?.profile.is_none());
        let keys = [pat, lee, pat];
        let selected = Member::values(|m| (m.profile.visible, m.profile.alias));
        assert_eq!(
            selected.get(keys).await?,
            [
                Some((Some(true), None)),
                Some((None, None)),
                Some((Some(true), None))
            ]
        );
        assert_eq!(Member::filter(|m| m.profile.is_null()).one().await?.id, lee);
        assert_eq!(Member::filter(|m| m.profile.visible).one().await?.id, pat);
        assert_eq!(
            Profile::filter(|p| p.owner.belongs_to(pat)).one().await?.id,
            profile.id
        );
        assert_eq!(
            Profile::with(|p| p.owner).get(profile.id).await?.owner.id,
            pat
        );
        assert_eq!(
            Member::get(pat).await?.load(|m| m.profile.visible).await?,
            Some(true)
        );
        assert!(matches!(
            assert_queries(0, Member::values(|m| m.notes.content).all()).await,
            Err(Error::Forbidden)
        ));
        Ok(())
    })
    .await?;
    let mut tx = app.transaction().await?;
    tx.delete(&Member::query(), pat, None).await?;
    assert_eq!(tx.count(&Profile::query()).await?, 0);
    tx.commit().await?;
    app.scope(self_reference()).await
}

async fn self_reference() -> Result<()> {
    let add = |name: &str, previous: Option<Key<Edition>>| {
        Edition::create([
            Edition::TITLE.set(name.to_owned()),
            Edition::PREVIOUS.set(previous.map(OneToOne::new)),
        ])
    };
    let a = add("A", None).await?;
    let b = add("B", Some(a.id)).await?;
    let c = add("C", Some(b.id)).await?;
    let titles = Edition::order_by(|e| e.next.title.asc());
    let results = titles
        .clone()
        .values(|e| (e.previous.title, e.next.title))
        .all()
        .await?;
    assert_eq!(
        results,
        [
            (None, Some("B".into())),
            (Some("A".into()), Some("C".into())),
            (Some("B".into()), None)
        ]
    );
    let joined = titles.with(|e| (e.next, e.previous)).all().await?;
    assert_eq!(joined[1].previous.as_ref().unwrap().id, a.id);
    assert_eq!(joined[1].next.as_ref().unwrap().id, c.id);
    assert_eq!(
        Edition::filter(|e| e.next.title.eq("B")).one().await?.id,
        a.id
    );
    Ok(())
}
