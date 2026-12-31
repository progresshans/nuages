//! Inventory tags use scoped integer links in Shop. This fixture covers
//! directed self-links, UUID endpoints and rollback after a partial edit.
mod generated;
use nuages::{
    data::{ManyToMany, RelationChanges},
    prelude::*,
};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[derive(Model)]
#[model(name = "graph.Person", table = "graph_person",
        many_to_many(friends = Self, through = FRIENDS),
        many_to_many(endorsed = Self, through = ENDORSEMENTS))]
struct Person {
    id: UuidKey<Self>,
    active: bool,
}

// A pair can occur more than once here. The payload remains accessible
// on the underlying link query, while a user appears in a set only once.
#[derive(Model)]
#[model(name = "graph.Endorsement", table = "graph_endorsement")]
struct Endorsement {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    source: UuidRef<Person>,
    #[column(on_delete = Restrict)]
    target: UuidRef<Person>,
    score: i64,
}

const ENDORSEMENTS: ManyToMany<Person, Endorsement, Person> =
    ManyToMany::new(Endorsement::SOURCE, Endorsement::TARGET);

#[derive(Model)]
#[model(name = "graph.Follow", table = "graph_follow", unique(source, target))]
struct Follow {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    source: UuidRef<Person>,
    #[column(on_delete = Restrict)]
    target: UuidRef<Person>,
}

#[derive(Model)]
#[model(name = "graph.Mentor", table = "graph_mentor", unique(teacher, pupil))]
struct Mentor {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    teacher: UuidRef<Person>,
    #[column(on_delete = Restrict, unique)]
    pupil: UuidRef<Person>,
}

#[derive(Model)]
#[model(
    name = "graph.Consent",
    table = "graph_consent",
    unique(source, target)
)]
struct Consent {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    source: UuidRef<Person>,
    #[column(on_delete = Restrict)]
    target: UuidRef<Person>,
    note: Option<String>,
}

#[derive(Model)]
#[model(name = "graph.Log", table = "graph_log", audit = Required, unique(source, target))]
struct Log {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    source: UuidRef<Person>,
    #[column(on_delete = Restrict)]
    target: UuidRef<Person>,
}

const FRIENDS: ManyToMany<Person, Follow, Person> = ManyToMany::new(Follow::SOURCE, Follow::TARGET);
const CONSENTS: ManyToMany<Person, Consent, Person> =
    ManyToMany::new(Consent::SOURCE, Consent::TARGET);

projection! { Name for Person { id } }
projection! {
    Profile for Person {
        id,
        #[from_query(many = Person, through = FRIENDS, query = active_members)]
        friends: Vec<Name>,
    }
}
fn active_members() -> QuerySet<Person> {
    Person::filter(|p| p.active)
}

pub(super) fn register(app: App) -> App {
    generated::register(app)
        .model::<Person>()
        .model::<Endorsement>()
        .model::<Follow>()
        .model::<Mentor>()
        .model::<Consent>()
        .model::<Log>()
}

static CALLS: AtomicUsize = AtomicUsize::new(0);
pub(super) fn observe(sql: &str) {
    if sql.contains("graph_person") || sql.contains("graph_follow") {
        CALLS.fetch_add(1, Relaxed);
    }
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    Box::pin(generated::exercise(app)).await?;
    let people = Person::query();
    let mut tx = app.transaction().await?;
    let member = |active| vec![Person::ACTIVE.set(active)];
    let author = tx.insert(member(true)).await?.id;
    let first = tx.insert(member(true)).await?.id;
    let later = tx.insert(member(false)).await?.id;
    let third = tx.insert(member(true)).await?.id;

    for (target, score) in [(first, 1), (first, 2), (later, 3)] {
        tx.insert(vec![
            Endorsement::SOURCE.set(UuidRef::new(author)),
            Endorsement::TARGET.set(UuidRef::new(target)),
            Endorsement::SCORE.set(score),
        ])
        .await?;
    }
    let mut friends = FRIENDS.edit(&mut tx, author)?;
    assert_eq!(
        friends.add(&[first, first, later]).await?,
        RelationChanges {
            added: 2,
            removed: 0
        }
    );
    assert_eq!(friends.add(&[first]).await?, RelationChanges::default());
    assert_eq!(friends.remove(&[third]).await?, RelationChanges::default());
    let own = FRIENDS.links_for(author)?;
    let retained = own.refine(Follow::TARGET.belongs_to(first));
    let original = tx.one(&retained).await?.id;
    // Direction matters even though both columns reference the same table.
    tx.through(&people, first, Follow::SOURCE, Follow::TARGET, &people)?
        .add(&[author])
        .await?;
    tx.commit().await?;

    let mut snapshot = app.snapshot().await?;
    assert!(matches!(
        FRIENDS.edit(&mut snapshot, author),
        Err(Error::Forbidden)
    ));
    let directed = Follow::filter(|f| f.source.active & !f.target.active);
    assert_eq!(snapshot.one(&directed).await?.target.id(), later);
    let nested = Person::filter(|p| p.friends.friends.id.eq(later));
    assert_eq!(snapshot.keys(&nested).await?, [first]);
    let visible = people.refine(FRIENDS.matching_in(&own, &active_members())?);
    assert_eq!(snapshot.keys(&visible).await?, [author]);
    assert_eq!(
        snapshot
            .count(&people.refine(FRIENDS.matching(&people)?))
            .await?,
        2
    );
    let profiles =
        nuages::data::assert_queries(2, visible.page_as::<Profile>(&mut snapshot, 1, 5)).await?;
    assert_eq!(profiles.items.len(), 1);
    let profile = &profiles.items[0];
    assert_eq!(profile.id, author);
    assert_eq!(profile.friends.len(), 1);
    assert_eq!(profile.friends[0].id, first);
    snapshot.commit().await?;
    app.snapshot()
        .await?
        .run(async {
            let targets = Person::query().order_by(|p| p.active).limit(2);
            let same = Person::filter(|p| p.endorsed.count().eq(2))
                .prefetch(|p| p.endorsed.query(targets));
            let (person, stats) = nuages::data::measure_queries(same.one()).await;
            let person = person?;
            assert_eq!((stats.statements, stats.rows_returned), (2, 3));
            assert_eq!(person.id, author);
            assert_eq!(
                person.endorsed.iter().map(|p| p.id).collect::<Vec<_>>(),
                [first, later]
            );
            assert_eq!(ENDORSEMENTS.links_for(author)?.count().await?, 3);
            let people = Person::with(|p| p.friends.friends);
            let me = nuages::data::assert_queries(3, people.get(author)).await?;
            assert_eq!(me.friends.len(), 2);
            let friend = me.friends.iter().find(|friend| friend.id == first).unwrap();
            assert_eq!(friend.friends.len(), 1);
            assert_eq!(friend.friends[0].id, author);
            let active = Person::filter(|p| p.active).order_by(|p| p.id).limit(1);
            let selected = Person::prefetch(|p| p.friends.query(active));
            let (rows, stats) = nuages::data::measure_queries(selected.all()).await;
            let rows = rows?;
            assert_eq!((stats.statements, stats.rows_returned), (2, 6));
            assert_eq!(
                rows.iter().find(|p| p.id == author).unwrap().friends[0].id,
                first
            );
            assert_eq!(
                rows.iter().find(|p| p.id == first).unwrap().friends[0].id,
                author
            );
            Ok(())
        })
        .await?;

    let mut tx = app.transaction().await?;
    assert!(matches!(
        tx.through(&people, author, Follow::SOURCE, Follow::SOURCE, &people),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        CONSENTS.edit(&mut tx, author),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.through(&people, author, Log::SOURCE, Log::TARGET, &people),
        Err(Error::Forbidden)
    ));

    let active = people.refine(Person::ACTIVE.eq(true));
    // Replacing a subset must never silently drop the currently hidden edge.
    let result = tx
        .savepoint(async |inner| {
            FRIENDS
                .edit_filtered(inner, &people, author, &active)?
                .replace(&[first, third])
                .await
        })
        .await;
    assert!(matches!(result, Err(Error::NotFound)));
    assert_eq!(tx.count(&own).await?, 2);
    let result = tx
        .savepoint(async |inner| {
            inner
                .through(&active, later, Follow::SOURCE, Follow::TARGET, &people)?
                .add(&[author])
                .await
        })
        .await;
    assert!(matches!(result, Err(Error::NotFound)));

    let replaced = tx
        .through(&people, author, Follow::SOURCE, Follow::TARGET, &people)?
        .replace(&[third, first, third])
        .await?;
    assert_eq!(
        replaced,
        RelationChanges {
            added: 1,
            removed: 1
        }
    );
    assert_eq!(tx.one(&retained).await?.id, original);
    let mut changes = tx.through(&people, author, Follow::SOURCE, Follow::TARGET, &people)?;
    assert_eq!(
        changes.replace(&[first, third]).await?,
        RelationChanges::default()
    );
    assert_eq!(changes.remove(&[third, third]).await?.removed, 1);
    assert_eq!(changes.replace(&[]).await?.removed, 1);
    assert_eq!(tx.count(&own).await?, 0);
    assert_eq!(tx.one(&Follow::query()).await?.source.id(), first);

    // An extra uniqueness rule will make INSERT fail *after* a DELETE.
    tx.through(&people, author, Mentor::TEACHER, Mentor::PUPIL, &people)?
        .add(&[first])
        .await?;
    tx.through(&people, third, Mentor::TEACHER, Mentor::PUPIL, &people)?
        .add(&[later])
        .await?;
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    let failed = tx
        .through(&people, author, Mentor::TEACHER, Mentor::PUPIL, &people)?
        .replace(&[later])
        .await;
    assert!(matches!(failed, Err(Error::Duplicate)), "{failed:?}");
    assert!(matches!(tx.commit().await, Err(Error::Storage)));
    let mut tx = app.transaction().await?;
    assert_eq!(
        tx.one(&QuerySet::new(Mentor::TEACHER.belongs_to(author)))
            .await?
            .pupil
            .id(),
        first
    );

    // Query count grows with bind batches, never one lookup per target.
    const N: usize = 905;
    tx.insert_many((0..N).map(|_| member(true)).collect())
        .await?;
    let ids = tx.keys(&people).await?;
    let mut all = tx.through(&people, author, Follow::SOURCE, Follow::TARGET, &people)?;
    CALLS.store(0, Relaxed);
    assert_eq!(all.add(&ids).await?.added, ids.len());
    let calls = CALLS.load(Relaxed);
    assert!(
        (1..N / 10).contains(&calls),
        "{calls} statements for {} links",
        ids.len()
    );
    assert_eq!(all.remove(&ids).await?.removed, ids.len());
    assert_eq!(tx.count(&own).await?, 0);
    tx.rollback().await
}

#[cfg(all(feature = "images", feature = "sqlite"))]
#[tokio::test]
async fn links_with_command_images_require_individual_retirement() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = App::new("Images")
        .accounts(Accounts::username())
        .commands()
        .model::<Person>()
        .model::<Follow>()
        .command_images::<Follow>(ImageOptions::default())
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let people = Person::query();
    let mut tx = app.transaction().await?;
    assert!(matches!(
        tx.through(
            &people,
            UuidKey::<Person>::new_v4()?,
            Follow::SOURCE,
            Follow::TARGET,
            &people
        ),
        Err(Error::Invalid(_))
    ));
    tx.rollback().await?;
    app.close().await;
    Ok(())
}
