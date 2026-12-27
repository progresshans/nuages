use crate::{
    App, Error, Project, Result,
    data::{Filter, Key, Model, Query, Ref},
    db::{self, Pool},
};
use std::path::Path;

mod partial;

// The public source shape produced by inspect_db for the shared fixture.
#[derive(Model)]
#[model(
    name = "legacy.LegacyPublisher",
    table = "legacy_publisher",
    unique(code)
)]
struct LegacyPublisher {
    id: Key<Self>,
    #[column(max_len = 28)]
    code: String,
}

#[derive(Model)]
#[model(
    name = "legacy.LegacyBook",
    table = "legacy_book",
    unique(publisher, title),
    index(title)
)]
struct LegacyBook {
    id: Key<Self>,
    #[column(on_delete=SetNull)]
    publisher: Option<Ref<LegacyPublisher>>,
    #[column(max_len = 80)]
    title: String,
    memo: Option<String>,
    stock: i64,
}

#[derive(Model)]
#[model(name = "legacy.Hidden", table = "legacy_book")]
struct Alias {
    id: Key<Self>,
    #[column(on_delete=SetNull)]
    publisher: Option<Ref<LegacyPublisher>>,
}

#[derive(Model)]
#[model(name="legacy.Protected",table="legacy_publisher",audit=Required)]
struct Protected {
    id: Key<Self>,
    code: String,
}

#[derive(Model)]
#[model(name = "legacy.Secret", table = "NUAGES_internal")]
struct Reserved {
    id: Key<Self>,
    token: Option<String>,
}

#[derive(Model)]
#[model(
    name = "legacy.Mismatch",
    table = "legacy_book",
    unique(title, publisher),
    index(stock)
)]
struct Mismatch {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    publisher: Option<Ref<LegacyPublisher>>,
    #[column(max_len = 11)]
    title: Option<String>,
    stock: String,
    extra: i64,
}

#[derive(Model)]
#[model(name="legacy.Delivery",table="legacy_delivery",scope=publisher)]
struct Delivery {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    publisher: Ref<LegacyPublisher>,
    units: i64,
}

fn forbidden<T>(result: Result<T>) {
    assert!(matches!(result, Err(Error::Forbidden)));
}

pub(in crate::data::migration::catalog) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    root: &Path,
    project: &Project,
) -> Result<()> {
    for sql in [
        "INSERT INTO legacy_publisher(code) VALUES ('A'),('B')",
        "INSERT INTO legacy_book(publisher_id,title,stock) SELECT id,'Inside',8 FROM legacy_publisher WHERE code='A'",
        "CREATE TABLE legacy_delivery(id BIGINT NOT NULL PRIMARY KEY, publisher_id BIGINT NOT NULL,
         units BIGINT NOT NULL, UNIQUE(publisher_id,id), FOREIGN KEY(publisher_id) REFERENCES legacy_publisher(id) ON DELETE RESTRICT)",
        "INSERT INTO legacy_delivery(id,publisher_id,units) SELECT id,id,1 FROM legacy_publisher"
    ] {
        db::query(sql).execute(pool).await?;
    }
    partial::exercise(pool, project).await?;
    let existing = project
        .existing()
        .model::<LegacyPublisher>()
        .model::<LegacyBook>()
        .model::<Delivery>();
    let check = existing.compare().await?;
    assert!(check.is_compatible(), "{check:?}");
    assert!(!check.warnings.is_empty());
    let first = existing
        .read(async |tx| {
            assert!(tx.is_read_only());
            let books = LegacyBook::query().asc(|b| b.id);
            let publishers = LegacyPublisher::query();
            let publisher = tx
                .one(&LegacyPublisher::filter(|p| p.code.eq("A".into())))
                .await?;
            let rows = books
                .project(LegacyBook::TITLE)
                .select_related(
                    LegacyBook::PUBLISHER,
                    publishers.project(LegacyPublisher::CODE),
                )?
                .page(tx, 1, 10)
                .await?
                .items;
            assert_eq!(
                rows,
                vec![
                    ("not-in-the-draft".to_owned(), None),
                    ("Inside".into(), Some("A".into()))
                ]
            );
            // Reusing the same physical table under an unmapped type must not
            // grant access, even as a correlated child of a permitted parent.
            forbidden(tx.count(&Alias::query()).await);
            forbidden(
                tx.count(&Query::new(Filter::related(
                    Alias::PUBLISHER,
                    Filter::all(),
                )))
                .await,
            );
            forbidden(tx.lock_one(&publishers).await);
            forbidden(tx.insert(vec![LegacyPublisher::CODE.set("C".into())]).await);
            forbidden(
                tx.update_where(&books, vec![LegacyBook::STOCK.set(1)])
                    .await,
            );
            forbidden(tx.delete_where(&books).await);
            forbidden(tx.after_commit(|| panic!("read-only hook")));
            forbidden(tx.count(&Delivery::query()).await);
            tx.scope(publisher.id)?;
            let delivery = tx.one(&Delivery::query()).await?;
            assert_eq!(delivery.publisher.id(), publisher.id);
            assert_eq!(delivery.units, 1);
            tx.first(&books).await
        })
        .await?
        .unwrap();
    assert_eq!(first.stock, 99);
    assert!(first.publisher.is_none() && first.memo.is_none());
    assert!(!project.has_direct_access::<LegacyBook>());

    let managed = base().model::<Protected>().project(root)?;
    forbidden(
        managed
            .existing()
            .model::<LegacyPublisher>()
            .compare()
            .await,
    );
    forbidden(project.existing().model::<Protected>().compare().await);
    forbidden(project.existing().model::<Reserved>().compare().await);
    forbidden(
        managed
            .existing()
            .partial::<LegacyPublisher>()
            .compare()
            .await,
    );
    forbidden(project.existing().partial::<Protected>().compare().await);
    forbidden(project.existing().partial::<Reserved>().compare().await);
    assert!(
        project
            .existing()
            .model::<LegacyBook>()
            .compare()
            .await
            .is_err()
    );
    assert!(
        project
            .existing()
            .model::<LegacyPublisher>()
            .model::<LegacyBook>()
            .model::<Alias>()
            .compare()
            .await
            .is_err()
    );

    let wrong = project
        .existing()
        .model::<LegacyPublisher>()
        .model::<Mismatch>()
        .compare()
        .await?;
    assert!(!wrong.is_compatible());
    for clue in [
        "title: nullability",
        "title: expected length",
        "stock: incompatible",
        "extra: missing",
        "unexpected column",
        "publisher_id: delete rule",
        "missing unique key",
        "missing index",
    ] {
        assert!(
            wrong.differences.iter().any(|s| s.contains(clue)),
            "{clue} {wrong:?}"
        );
    }

    // The prior successful report is not a capability. Recheck after DDL.
    db::query("ALTER TABLE legacy_book ADD COLUMN extra BIGINT")
        .execute(pool)
        .await?;
    let mismatch: Result<()> = existing.read(async |_| panic!("ran after drift")).await;
    assert!(matches!(mismatch, Err(Error::Schema(_))));
    assert!(!root.join("migrations").exists());
    Ok(())
}
