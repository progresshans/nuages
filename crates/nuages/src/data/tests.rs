use super::Assignment;
use crate as cloud;
use cloud::data::{Change, Filter, Key, Migrations, Model as Record, QuerySet, Ref, Revision};
use cloud::{Error, Result, db::Conn};
use serde_json::json;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use tempfile::tempdir;

async fn insert<M: Record>(conn: &mut Conn, values: Vec<Assignment<M>>) -> Result<M> {
    super::query::insert_scoped(conn, values, None).await
}

#[derive(Record)]
#[model(name = "catalog.Tag", table = "catalog_tag", crate = "cloud")]
struct Tag {
    id: Key<Tag>,
    #[column(max_len = 60, unique)]
    name: String,
}

mod v2 {
    use super::*;
    type Text = String;

    #[derive(Record)]
    #[model(name = "catalog.Tag", table = "catalog_tag")]
    pub struct Tag {
        pub id: Key<Tag>,
        #[column(max_len = 60, unique)]
        pub name: Text,
        pub slug: Option<String>,
    }
}

#[derive(Record)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
#[schema(fields(id, name, slug(read_only)))]
struct Relabeled {
    id: Key<Relabeled>,
    #[column(label = "새 이름", max_len = 60, unique)]
    name: String,
    slug: Option<String>,
}

#[tokio::test]
async fn tag_upgrade_preserves_data_and_allocated_keys() -> Result<()> {
    let dir = tempdir()?;
    let opts = SqliteConnectOptions::new()
        .filename(dir.path().join("tags.db"))
        .create_if_missing(true);
    let mut db = Conn::from(SqliteConnection::connect_with(&opts).await?);
    let first = Migrations::new(dir.path()).model::<Tag>();
    assert!(first.make()?.is_some());
    let (create_plan, complete) = first.plan(db.sqlite()).await?;
    assert!(complete && create_plan.contains("AUTOINCREMENT"));
    assert_eq!(
        first.status(db.sqlite()).await?.entries[0].state,
        crate::data::MigrationState::Pending
    );
    assert_eq!(first.apply(db.sqlite()).await?, 1);
    assert_eq!(first.apply(db.sqlite()).await?, 0);
    assert!(!Tag::NAME.field().readable);
    let all = QuerySet::<Tag>::new(Filter::all());
    let text = "한😀".repeat(30);
    let existing =
        insert::<Tag>(&mut db, TagCreate { name: text.clone() }.into_assignments()).await?;
    let id = existing.id;
    assert_eq!(serde_json::to_value(id)?, json!(id.to_string()));
    assert_eq!(existing.name, text);
    assert!(matches!(
        insert::<Tag>(&mut db, vec![Tag::NAME.set(text.clone())]).await,
        Err(Error::Duplicate)
    ));
    for invalid in [format!("{text}!"), "nul\0value".into()] {
        assert!(
            insert::<Tag>(&mut db, vec![Tag::NAME.set(invalid.clone())])
                .await
                .is_err()
        );
        assert!(
            sqlx::query("INSERT INTO catalog_tag(name) VALUES (?)")
                .bind(invalid)
                .execute(db.sqlite())
                .await
                .is_err()
        );
    }
    let mut highest = 0;
    for name in ["Cafe", "cafe", "café", "café "] {
        let row = insert::<Tag>(&mut db, vec![Tag::NAME.set(name.into())]).await?;
        highest = row.id.get();
    }
    assert_eq!(
        all.clone()
            .filter_expr(Tag::NAME.eq("café"))
            .count_on(&mut db)
            .await?,
        1
    );
    assert_eq!(all.count_on(&mut db).await?, 5);
    assert!(matches!(
        all.one_on(&mut db).await,
        Err(Error::MultipleObjects)
    ));
    let updated = all
        .update_on(
            &mut db,
            Key::new(highest)?,
            None,
            vec![Tag::NAME.set("new".into())],
        )
        .await?;
    assert_eq!(updated.name, "new");
    for old in all
        .clone()
        .filter_expr(!Tag::ID.eq(id))
        .keys_on(&mut db)
        .await?
    {
        all.delete_on(&mut db, old, None).await?;
    }
    assert!(matches!(
        all.get_on(&mut db, updated.id).await,
        Err(Error::NotFound)
    ));
    drop(db);

    let mut db = Conn::from(SqliteConnection::connect_with(&opts).await?);
    let next = Migrations::new(dir.path()).model::<v2::Tag>();
    assert!(next.make()?.is_some());
    let (plan, complete) = next.plan(db.sqlite()).await?;
    assert!(complete && plan.contains("ADD COLUMN"));
    assert!(!plan.contains("DROP TABLE"));
    assert_eq!(next.apply(db.sqlite()).await?, 1);
    let tags = QuerySet::<v2::Tag>::new(Filter::all());
    let kept = tags.one_on(&mut db).await?;
    assert_eq!(
        (kept.id.get(), &kept.name, kept.slug),
        (id.get(), &text, None)
    );
    let patch = v2::TagPatch {
        slug: Change::Set(Some("slug".into())),
        ..Default::default()
    };
    tags.update_on(&mut db, kept.id, None, patch.into_assignments())
        .await?;
    assert_eq!(
        tags.get_on(&mut db, kept.id).await?.slug.as_deref(),
        Some("slug")
    );
    let new = insert::<v2::Tag>(&mut db, vec![v2::Tag::NAME.set("fresh".into())]).await?;
    assert!(new.id.get() > highest);
    assert_eq!(next.apply(db.sqlite()).await?, 0);
    let display = Migrations::new(dir.path()).model::<Relabeled>();
    assert!(display.make()?.is_none());
    display.check(db.sqlite()).await?;
    assert_eq!(Relabeled::NAME.field().label, "새 이름");
    assert!(!Relabeled::SLUG.field().update);

    let mut fresh = SqliteConnection::connect(":memory:").await?;
    assert_eq!(next.apply(&mut fresh).await?, 2);
    next.check(&mut fresh).await?;
    Ok(())
}

#[tokio::test]
async fn history_tampering_drift_and_unsupported_changes_stop_without_data_loss() -> Result<()> {
    let dir = tempdir()?;
    let mut db = Conn::from(SqliteConnection::connect(":memory:").await?);
    let initial = Migrations::new(dir.path()).model::<v2::Tag>();
    let file = initial.make()?.unwrap();
    initial.apply(db.sqlite()).await?;
    let saved = insert::<v2::Tag>(&mut db, vec![v2::Tag::NAME.set("safe".into())]).await?;
    let original = std::fs::read_to_string(&file)?;
    std::fs::write(&file, format!("{original}\n"))?;
    assert!(matches!(
        initial.apply(db.sqlite()).await,
        Err(Error::Schema(_))
    ));
    std::fs::write(&file, &original)?;
    initial.check(db.sqlite()).await?;
    let downgrade = Migrations::new(dir.path()).model::<Tag>();
    assert!(matches!(downgrade.make(), Err(Error::Schema(_))));
    sqlx::query("ALTER TABLE catalog_tag ADD COLUMN surprise TEXT")
        .execute(db.sqlite())
        .await?;
    assert!(matches!(
        initial.status(db.sqlite()).await,
        Err(Error::Schema(_))
    ));
    assert!(matches!(
        initial.apply(db.sqlite()).await,
        Err(Error::Schema(_))
    ));
    assert_eq!(
        QuerySet::<v2::Tag>::new(Filter::all())
            .get_on(&mut db, saved.id)
            .await?
            .name,
        "safe"
    );
    Ok(())
}

#[tokio::test]
async fn failing_ddl_rolls_back_tables_and_history_then_a_fixed_plan_can_run() -> Result<()> {
    let dir = tempdir()?;
    let failed = Migrations::new(dir.path()).module("bad","CREATE TABLE profiles (id INTEGER PRIMARY KEY); CREATE INDEX invalid ON profiles (missing);");
    let file = failed.make()?.unwrap();
    let mut db = SqliteConnection::connect(":memory:").await?;
    assert!(matches!(failed.apply(&mut db).await, Err(Error::Schema(_))));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('profiles','nuages_migrations')"
        )
        .fetch_one(&mut db)
        .await?,
        0
    );
    std::fs::remove_file(file)?;
    let fixed = Migrations::new(dir.path())
        .module("fixed", "CREATE TABLE profiles (id INTEGER PRIMARY KEY);");
    fixed.make()?;
    assert_eq!(fixed.apply(&mut db).await?, 1);
    fixed.check(&mut db).await
}

#[tokio::test]
async fn simultaneous_appliers_observe_the_same_completed_history() -> Result<()> {
    let dir = tempdir()?;
    let opts = SqliteConnectOptions::new()
        .filename(dir.path().join("db.sqlite"))
        .create_if_missing(true);
    let mut a = SqliteConnection::connect_with(&opts).await?;
    let mut b = SqliteConnection::connect_with(&opts).await?;
    let history = Migrations::new(dir.path()).model::<Tag>();
    history.make()?;
    let (x, y) = tokio::join!(history.apply(&mut a), history.apply(&mut b));
    assert_eq!(x? + y?, 1);
    history.check(&mut b).await
}

// The account table is installed by the module below. Querying its keys
// directly uses a model projection of the two visible fields.
#[derive(Record)]
#[model(name = "board.Author", table = "author")]
struct Author {
    id: Key<Self>,
    username: String,
}

#[derive(Record)]
#[model(name="board.Article",table="board_article",audit=Required)]
#[schema(fields(
    id,
    title,
    content,
    author(fields(id, username)),
    published(read_only),
    review_note,
    version
))]
struct Article {
    id: Key<Article>,
    #[column(on_delete=Restrict,from_actor)]
    author: Ref<Author>,
    #[column(label = "제목", max_len = 120)]
    title: String,
    #[column(multiline)]
    content: String,
    review_note: Option<String>,
    #[column(default = false)]
    published: bool,
    version: Revision,
}

#[tokio::test]
async fn scoped_joins_subqueries_filters_and_versioned_mutations() -> Result<()> {
    let dir = tempdir()?;
    let mut db = Conn::from(SqliteConnection::connect(":memory:").await?);
    assert!(
        Migrations::new(dir.path())
            .model::<Article>()
            .validate()
            .is_err()
    );
    let schema = Migrations::new(dir.path()).module("accounts","CREATE TABLE author (id INTEGER PRIMARY KEY AUTOINCREMENT, username TEXT NOT NULL, secret TEXT);").model::<Article>();
    schema.make()?;
    schema.apply(db.sqlite()).await?;
    sqlx::query("INSERT INTO author(username) VALUES ('A'),('B'),('C')")
        .execute(db.sqlite())
        .await?;
    let a = Key::<Author>::new(1)?;
    let b = Key::<Author>::new(2)?;
    let values = |author, title: &str| {
        let mut values = ArticleCreate {
            title: title.into(),
            content: "Body".into(),
            review_note: None,
        }
        .into_assignments();
        values.push(Article::AUTHOR.set(Ref::new(author)));
        values
    };
    let draft = insert::<Article>(&mut db, values(a, "Draft %_")).await?;
    let hidden = insert::<Article>(&mut db, values(b, "Draft 22")).await?;
    assert!(matches!(
        insert::<Article>(&mut db, values(Key::new(9)?, "orphan")).await,
        Err(Error::Constraint)
    ));
    assert!(
        sqlx::query("DELETE FROM author WHERE id=1")
            .execute(db.sqlite())
            .await
            .is_err()
    );
    let public = insert::<Article>(&mut db, values(b, "News")).await?;
    assert!(!Article::AUTHOR.field().create);
    assert!(!Article::PUBLISHED.field().update);
    assert!(!Article::VERSION.field().create);
    assert_eq!(draft.version, Revision::INITIAL);
    assert_eq!(draft.value(Article::AUTHOR.field()), json!("1"));
    let all = QuerySet::new(Filter::all());
    let approved = all
        .update_on(
            &mut db,
            public.id,
            Some(public.version),
            vec![Article::assignment(
                Article::PUBLISHED.field(),
                json!(true),
            )?],
        )
        .await?;
    assert_eq!(approved.version.get(), 2);
    assert!(matches!(
        all.update_on(&mut db, public.id, Some(public.version), vec![])
            .await,
        Err(Error::StaleVersion)
    ));
    let touched = all
        .update_on(&mut db, public.id, Some(approved.version), vec![])
        .await?;
    assert_eq!(touched.version.get(), 3);
    assert!(matches!(
        all.delete_on(&mut db, public.id, None).await,
        Err(Error::Invalid(_))
    ));
    let scope = Article::PUBLISHED
        .eq(true)
        .or(Article::AUTHOR.belongs_to(a));
    let visible = QuerySet::new(scope.clone()).order_by_expr(Article::ID.desc());
    let joined = visible
        .page_with(
            &mut db,
            super::ListWindow::page(1, 1)?,
            &[(Article::AUTHOR.field(), "username")],
        )
        .await?;
    assert!(joined.has_next);
    assert_eq!(joined.items[0].0.id, public.id);
    assert_eq!(joined.items[0].1["author"], "B");
    let (row, author_id) = visible
        .get_with(&mut db, draft.id, &[(Article::AUTHOR.field(), "id")])
        .await?;
    assert_eq!(row.id, draft.id);
    assert_eq!(author_id["author"], a.to_string());
    assert_eq!(
        visible.get_for_update(&mut db, public.id).await?.version,
        touched.version
    );
    assert!(
        visible
            .get_with(&mut db, draft.id, &[(Article::AUTHOR.field(), "secret")])
            .await
            .is_err()
    );
    assert_eq!(visible.page_on(&mut db, 2, 1).await?.items[0].id, draft.id);
    assert!(matches!(
        visible.get_on(&mut db, hidden.id).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        visible
            .update_on(&mut db, hidden.id, Some(hidden.version), vec![])
            .await,
        Err(Error::NotFound)
    ));
    let drafts = Article::PUBLISHED.eq(false).or(Article::ID.eq(hidden.id));
    assert_eq!(
        visible
            .clone()
            .filter_expr(drafts.clone())
            .count_on(&mut db)
            .await?,
        1
    );
    let parents =
        QuerySet::<Author>::new(Filter::related(Article::AUTHOR, scope.clone().and(drafts)));
    assert_eq!(parents.keys_on(&mut db).await?, vec![a]);
    assert_eq!(
        QuerySet::<Author>::new(Filter::related(Article::AUTHOR, scope))
            .keys_on(&mut db)
            .await?,
        vec![a, b]
    );
    assert_eq!(
        visible
            .clone()
            .filter_expr(Article::TITLE.contains("%_"))
            .one_on(&mut db)
            .await?
            .id,
        draft.id
    );
    assert!(
        !visible
            .clone()
            .filter_expr(Filter::contains(Article::TITLE.field(), "' OR 1=1 --")?)
            .exists_on(&mut db)
            .await?
    );
    assert!(
        !visible
            .clone()
            .filter_expr(Article::ID.is_in([]))
            .exists_on(&mut db)
            .await?
    );
    assert_eq!(
        visible
            .clone()
            .filter_expr(Article::REVIEW_NOTE.is_null())
            .count_on(&mut db)
            .await?,
        2
    );
    assert_eq!(
        visible
            .clone()
            .filter_expr(!Article::REVIEW_NOTE.eq(Some("x".into())))
            .count_on(&mut db)
            .await?,
        0
    );
    assert!(
        !visible
            .clone()
            .filter_expr(Article::TITLE.contains("draft"))
            .exists_on(&mut db)
            .await?
    );
    for invalid in [Article::TITLE.contains("a\0b"), Article::TITLE.eq("a\0b")] {
        assert!(matches!(
            visible.clone().filter_expr(invalid).count_on(&mut db).await,
            Err(Error::Invalid("title"))
        ));
    }
    assert_eq!(visible.first_on(&mut db).await?.unwrap().id, public.id);
    assert!(!approved.title.is_empty());
    assert_eq!(visible.count_on(&mut db).await?, 2);
    Ok(())
}

#[tokio::test]
async fn managed_tables_reject_modified_behavior_and_broken_account_references() -> Result<()> {
    let root = tempdir()?;
    let history = Migrations::new(root.path())
        .module(
            "accounts",
            "CREATE TABLE author (id INTEGER PRIMARY KEY AUTOINCREMENT, username TEXT NOT NULL);",
        )
        .model::<Article>();
    history.make()?;
    let mut db = Conn::from(SqliteConnection::connect(":memory:").await?);
    history.apply(db.sqlite()).await?;
    sqlx::raw_sql("CREATE TABLE elsewhere(x TEXT); CREATE INDEX other ON elsewhere(x);")
        .execute(db.sqlite())
        .await?;
    history.check(db.sqlite()).await?;

    sqlx::query("CREATE UNIQUE INDEX changed ON board_article(title)")
        .execute(db.sqlite())
        .await?;
    assert!(matches!(
        history.plan(db.sqlite()).await,
        Err(Error::Schema(_))
    ));
    sqlx::raw_sql("DROP INDEX changed;
        CREATE TRIGGER unexpected BEFORE DELETE ON author BEGIN SELECT RAISE(ABORT,'blocked'); END;")
        .execute(db.sqlite()).await?;
    assert!(matches!(
        history.status(db.sqlite()).await,
        Err(Error::Schema(_))
    ));
    sqlx::raw_sql("DROP TRIGGER unexpected; CREATE TEMP TABLE author (id INTEGER);")
        .execute(db.sqlite())
        .await?;
    assert!(matches!(
        history.apply(db.sqlite()).await,
        Err(Error::Schema(_))
    ));
    sqlx::raw_sql("DROP TABLE temp.author; PRAGMA foreign_keys = OFF;")
        .execute(db.sqlite())
        .await?;
    assert!(matches!(
        history.check(db.sqlite()).await,
        Err(Error::Schema(_))
    ));
    sqlx::raw_sql("INSERT INTO board_article(author_id,title,content) VALUES (7,'old','orphan'); PRAGMA foreign_keys = ON;")
        .execute(db.sqlite()).await?;
    assert!(matches!(
        history.apply(db.sqlite()).await,
        Err(Error::Schema(_))
    ));
    sqlx::query("INSERT INTO author(id,username) VALUES (7,'restored')")
        .execute(db.sqlite())
        .await?;
    history.check(db.sqlite()).await?;
    assert_eq!(
        QuerySet::<Article>::new(Filter::all())
            .one_on(&mut db)
            .await?
            .author
            .id()
            .get(),
        7
    );
    Ok(())
}

#[tokio::test]
async fn invalid_module_relation_and_untrusted_migration_steps_never_commit() -> Result<()> {
    let root = tempdir()?;
    let history = Migrations::new(root.path()).module(
        "accounts",
        "CREATE TABLE profile (user_id INTEGER REFERENCES missing(id));",
    );
    let file = history.make()?.unwrap();
    let mut db = SqliteConnection::connect(":memory:").await?;
    assert!(matches!(
        history.apply(&mut db).await,
        Err(Error::Schema(_))
    ));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sqlite_schema")
            .fetch_one(&mut db)
            .await?,
        0
    );

    sqlx::query("CREATE TABLE existing(x TEXT)")
        .execute(&mut db)
        .await?;
    let mut tampered: serde_json::Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    tampered["statements"] = json!(["DROP TABLE existing"]);
    std::fs::write(file, serde_json::to_vec(&tampered)?)?;
    assert!(matches!(
        history.apply(&mut db).await,
        Err(Error::Schema(_))
    ));
    sqlx::query("INSERT INTO existing VALUES ('safe')")
        .execute(&mut db)
        .await?;
    Ok(())
}

#[test]
fn a_named_projection_keeps_the_selected_handles_and_order() {
    use cloud::data::{ReadSchema, schema as view};
    view!(TagView for Relabeled, fields(name,id), read_only);
    let names = <TagView as ReadSchema<Relabeled>>::FIELDS;
    assert_eq!(
        names,
        &[Relabeled::NAME.field().name, Relabeled::ID.field().name]
    );
    assert!(!names.contains(&"slug"));
}

#[tokio::test]
async fn a_configured_module_retains_its_original_definition() -> Result<()> {
    let dir = tempdir()?;
    let schema = |table: &str| {
        Migrations::new(dir.path()).module(
            "accounts",
            format!(r#"CREATE TABLE "{table}" (id INTEGER PRIMARY KEY AUTOINCREMENT);"#),
        )
    };
    let mut db = SqliteConnection::connect(":memory:").await?;
    assert!(matches!(
        schema("not\"valid").validate(),
        Err(Error::Schema(_))
    ));
    let current = schema("select");
    current.make()?;
    current.apply(&mut db).await?;
    let rebuilt = schema("select");
    assert!(rebuilt.make()?.is_none());
    rebuilt.check(&mut db).await?;
    let changed = schema("other_user");
    assert!(matches!(changed.make(), Err(Error::Schema(_))));
    assert!(matches!(
        changed.apply(&mut db).await,
        Err(Error::Schema(_))
    ));
    current.check(&mut db).await
}

#[derive(Record)]
#[model(name = "catalog.Slot", table = "catalog_slot")]
struct Slot {
    id: Key<Slot>,
    label: Option<String>,
    visible: Option<bool>,
    #[column(on_delete=Restrict)]
    tag: Option<Ref<Tag>>,
    #[column(default = true)]
    enabled: bool,
}

#[tokio::test]
async fn default_rows_nullable_sort_and_updates_that_leave_the_scope() -> Result<()> {
    let dir = tempdir()?;
    let project = crate::App::new("Catalog")
        .model::<Tag>()
        .model::<Slot>()
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let tag = tx.insert::<Tag>(vec![Tag::NAME.set("blue".into())]).await?;
    let first = tx.insert::<Slot>(vec![]).await?;
    assert!(first.enabled);
    assert_eq!((first.label, first.visible, first.tag), (None, None, None));
    let a = tx
        .insert::<Slot>(vec![
            Slot::LABEL.set(Some("a".into())),
            Slot::TAG.set(Some(Ref::new(tag.id))),
            Slot::VISIBLE.set(Some(true)),
        ])
        .await?;
    let b = tx
        .insert::<Slot>(vec![Slot::LABEL.set(Some("b".into()))])
        .await?;
    let last = tx
        .insert::<Slot>(vec![
            Slot::TAG.set(None),
            Slot::VISIBLE.set(None),
            Slot::LABEL.set(None),
        ])
        .await?;
    let all = QuerySet::<Slot>::new(Filter::all());
    for (order, ids) in [
        (Slot::LABEL.asc(), [a.id, b.id, first.id, last.id]),
        (Slot::LABEL.desc(), [b.id, a.id, first.id, last.id]),
    ] {
        assert_eq!(tx.keys(&all.clone().order_by_expr(order)).await?, ids);
    }
    let tagged = QuerySet::new(Slot::TAG.eq(Some(Ref::new(tag.id))));
    let clear = || vec![Slot::TAG.set(None), Slot::VISIBLE.set(None)];
    let changed = tx.update(&tagged, a.id, None, clear()).await?;
    assert_eq!(
        (changed.id, changed.tag, changed.visible),
        (a.id, None, None)
    );
    assert!(matches!(tx.get(&tagged, a.id).await, Err(Error::NotFound)));
    assert_eq!(tx.update(&all, a.id, None, clear()).await?.id, a.id);
    tx.commit().await?;
    app.close().await;
    Ok(())
}

#[cfg(feature = "images")]
#[tokio::test]
async fn failed_cover_detach_prevents_committing_a_caught_delete_error() -> Result<()> {
    let dir = tempdir()?;
    let project = crate::App::new("Catalog")
        .accounts(crate::auth::Accounts::username())
        .model::<Tag>()
        .command_images::<Tag>(crate::ImageOptions::default())
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let saved = tx.insert::<Tag>(vec![Tag::NAME.set("keep".into())]).await?;
    tx.commit().await?;

    let all = QuerySet::<Tag>::new(Filter::all());
    let mut tx = app.transaction().await?;
    // Within only this SQLite test transaction, fail the lookup made after
    // deleting the owner. The failed commit must undo the entire transaction.
    crate::db::query("ALTER TABLE nuages_cover RENAME TO unavailable_cover")
        .execute(tx.connection_mut())
        .await?;
    assert!(tx.delete(&all, saved.id, None).await.is_err());
    assert!(matches!(tx.commit().await, Err(Error::Storage)));
    let mut tx = app.transaction().await?;
    assert_eq!(tx.get(&all, saved.id).await?.name, "keep");
    tx.delete(&all, saved.id, None).await?;
    tx.commit().await?;
    app.close().await;
    Ok(())
}

#[test]
fn membership_and_resource_queries_must_agree_on_the_root() -> Result<()> {
    use super::{Column, Entity, Transaction};
    #[derive(Record)]
    #[model(name="catalog.Access",table="tag_access",scope=tag,unique(user,tag))]
    struct Access {
        id: Key<Self>,
        #[column(on_delete=Restrict)]
        tag: Ref<Tag>,
        #[column(on_delete=Restrict)]
        user: Ref<Author>,
        #[column(on_delete=Restrict)]
        sponsor: Ref<Author>,
        active: bool,
        pending: Option<bool>,
    }
    let check = Transaction::validate_membership::<Tag, Access, Author>;
    check(Access::USER, Access::ACTIVE)?;
    assert!(
        Transaction::validate_membership::<Author, Access, Author>(Access::USER, Access::ACTIVE)
            .is_err()
    );
    assert!(check(Access::SPONSOR, Access::ACTIVE).is_err());
    assert!(check(Access::USER, Column::__new(Access::PENDING.field())).is_err());

    let query = QuerySet::<Access>::new(Filter::all());
    assert!(matches!(
        query.clone().for_organization(None),
        Err(Error::Forbidden)
    ));
    let key = Key::<Tag>::new(1)?;
    assert!(matches!(
        query
            .clone()
            .for_organization(Some((Author::TABLE, key.into()))),
        Err(Error::Forbidden)
    ));
    let selected = (Tag::TABLE, key.into());
    let scoped = query.for_organization(Some(selected))?;
    let scoped = scoped.for_organization(Some(selected))?;
    let other = (Tag::TABLE, Key::<Tag>::new(2)?.into());
    assert!(matches!(
        scoped.for_organization(Some(other)),
        Err(Error::Forbidden)
    ));
    Ok(())
}
