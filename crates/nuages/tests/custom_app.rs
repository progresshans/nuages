//! An app with its own account table, non-Board names, a version alias,
//! and multiple views of the same model. No HTTP or database driver imports.
use nuages::prelude::*;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tracing_subscriber::prelude::*;

struct Member;
impl Entity for Member {
    const TABLE: &'static str = "members";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
}

#[derive(Model)]
#[model(name="notes.Memo",table="notes_entry",audit=Required)]
#[schema(fields(
    id,
    name,
    editor(fields(id, username)),
    resolved,
    internal,
    seq,
    action_url
))]
struct Entry {
    id: Key<Self>,
    #[column(label = "Summary", max_len = 64)]
    name: String,
    #[column(from_actor,on_delete=Restrict)]
    editor: Ref<Member>,
    #[column(default = false)]
    resolved: bool,
    internal: Option<String>,
    seq: Revision,
    action_url: Option<String>,
}

#[cfg(feature = "html")]
const RESOLVE: Action = Action::named("notes.resolve");

impl Policy for Entry {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(actor: &Actor) -> bool {
        actor.key_for::<Member>().is_some()
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        if Some(self.editor.id()) != actor.key_for() {
            return false;
        }
        match action {
            Action::Edit | Action::Delete => true,
            #[cfg(feature = "html")]
            RESOLVE => actor.is_staff() && !self.resolved,
            _ => false,
        }
    }
    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        fields.hide(Self::INTERNAL);
        fields
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
}

schema!(NameOnly for Entry, fields(id,name), read_only);

async fn summary(mut ctx: ListView<Entry>) -> Result<Response> {
    let key = Key::<Entry>::new(1)?;
    let first = ctx.get(key).await?.clone();
    let second = ctx.get(key).await?;
    assert_eq!(first, *second);
    assert!(first.get("editor").is_none());
    ctx.json(json!({"items":[first],"has_next":false,"page":1}))
}

fn app(accounts: Accounts) -> App {
    let items = Resource::<Entry>::new()
        .name("notes.entries")
        .api("/work/")
        .filter_by(Entry::RESOLVED)
        .search(Entry::NAME);
    #[cfg(feature = "html")]
    let items = items
        .pages("/notes/")
        .action(RESOLVE, "resolve", |_| Ok(vec![Entry::RESOLVED.set(true)]))
        .admin(
            Admin::at("/staff/")
                .column(Entry::NAME)
                .action(RESOLVE)
                .bulk_action(RESOLVE)
                .action_label_for(RESOLVE, "Resolve note"),
        );
    App::new("Notebook")
        .connections(1)
        .accounts(accounts)
        .mount(items)
        .mount(
            Resource::<Entry>::new()
                .name("notes.pending")
                .api("/pending/")
                .narrow(|_| Entry::RESOLVED.eq(false)),
        )
        .mount(
            Resource::<Entry>::new()
                .name("notes.names")
                .api("/names/")
                .read_as::<NameOnly>()
                .view(Route::list("summary", "/summary/", summary)),
        )
}

struct Queries(Arc<AtomicUsize>);
impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Queries {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[tokio::test]
async fn alternate_account_and_projected_views_share_one_storage_model() -> Result<()> {
    // This test binary has a single subscriber. Count statements, never values.
    let count = Arc::new(AtomicUsize::new(0));
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry().with(Queries(count.clone())),
    )
    .unwrap();
    let dir = tempfile::tempdir()?;
    assert!(matches!(
        app(Accounts::default()).project(dir.path()),
        Err(Error::Schema(_))
    ));
    let project = app(Accounts::default().user_model::<Member>()).project(dir.path())?;
    assert!(project.schema("Memo")?.contains("for Entry,"));
    let api = project.describe();
    let fields = &api["paths"]["/summary/"]["get"]["responses"]["200"]["content"]["application/json"]
        ["schema"]["properties"]["items"]["items"]["properties"];
    assert_eq!(fields.as_object().unwrap().len(), 2);
    assert!(fields.get("editor").is_none());
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let site = project.start().await?;
    let secret = "cliffs under winter rain";
    let member = site.auth()?.create_user("lark", secret).await?;
    assert!(member.key_for::<Member>().is_some() && member.key_for::<User>().is_none());
    assert!(member.key_for::<OtherMember>().is_none());
    site.auth()?.set_staff(member.id, true).await?;
    let mut owner = site.client();
    owner
        .post_json(
            "/api/auth/login/",
            json!({"username":"lark","password":secret}),
        )
        .await?
        .expect_status(200);
    let mut reader = site.client();
    let entries = |name: &str| json!({"name":name,"action_url":"/user-supplied/"});
    let created = owner
        .post_json("/work/", entries("First memo"))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(created["editor"]["username"], "lark");
    assert_eq!(created["seq"], 1);
    assert_eq!(created["action_url"], "/user-supplied/");
    #[cfg(feature = "html")]
    {
        let page = reader.get("/notes/1/").await?.expect_status(200);
        let markup = page.text()?.replace("&#x2f;", "/");
        assert!(markup.contains("/user-supplied/"));
        assert!(!markup.contains(r#"action="/user-supplied/""#));
    }
    let measure = |c: &Arc<AtomicUsize>| c.swap(0, Ordering::SeqCst);
    measure(&count);
    reader.get("/work/").await?.expect_status(200);
    let one = measure(&count);
    for i in 2..=10 {
        owner
            .post_json("/work/", entries(&format!("Note {i}")))
            .await?
            .expect_status(201);
    }
    measure(&count);
    let full = reader.get("/work/").await?.expect_status(200).json()?;
    let many = measure(&count);
    println!("Anonymous relation list, SQL statements for 1 row: {one}, 10 rows: {many}");
    assert!(
        one > 0 && many <= one,
        "relation reads must not grow with row count"
    );
    assert_eq!(full["items"].as_array().unwrap().len(), 10);
    assert!(
        full["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["editor"]["username"] == "lark")
    );
    let summary = owner.get("/summary/").await?.expect_status(200).json()?;
    assert_eq!(summary["items"][0], json!({"id":"1","name":"First memo"}));
    owner
        .patch_json(
            "/work/1/",
            json!({"seq":1,"internal":"private","name":"forged"}),
        )
        .await?
        .expect_status(403);
    #[cfg(feature = "html")]
    {
        let admin = owner.get("/staff/").await?.expect_status(200);
        assert!(admin.text()?.contains("First memo"));
        assert!(!admin.text()?.contains("field-internal"));
        owner
            .post_form(
                "/notes/1/edit/",
                &[("version", "1"), ("name", "Paper cranes")],
            )
            .await?
            .expect_status(303);
    }
    #[cfg(not(feature = "html"))]
    owner
        .patch_json("/work/1/", json!({"seq":1,"name":"Paper cranes"}))
        .await?
        .expect_status(200);
    assert_eq!(
        owner.get("/summary/").await?.json()?["items"][0]["name"],
        "Paper cranes"
    );
    // The change succeeds, but "pending" can no longer read the changed item.
    let changed = owner
        .patch_json("/pending/1/", json!({"seq":2,"resolved":true}))
        .await?
        .expect_status(204);
    assert!(changed.bytes().is_empty());
    reader.get("/pending/1/").await?.expect_status(404);
    assert_eq!(
        reader.get("/work/1/").await?.json()?["resolved"],
        Value::Bool(true)
    );
    owner.delete("/work/1/?seq=3").await?.expect_status(204);

    #[cfg(feature = "html")]
    {
        // Resolve one note and rename another. The filtered view should
        // exclude the first by state and the second by its search term.
        owner
            .post_form("/staff/2/publish/", &[("version", "1")])
            .await?
            .expect_status(404);
        owner
            .post_form("/staff/2/resolve/", &[("version", "1")])
            .await?
            .expect_status(303);
        owner
            .post_form(
                "/staff/3/change/",
                &[("version", "1"), ("name", "Calendar")],
            )
            .await?
            .expect_status(303);
        let list = owner
            .get("/staff/?resolved=false&q=Note")
            .await?
            .expect_status(200);
        let html = list.text()?.replace("&#x2f;", "/").replace("&amp;", "&");
        let bulk = "/staff/resolve-selected/";
        for target in ["/staff/4/resolve/", bulk] {
            let (_, form) = html
                .split_once(&format!(r#"action="{target}""#))
                .expect("resolve form");
            assert!(
                form.split_once("</form>")
                    .unwrap()
                    .0
                    .contains("Resolve note")
            );
        }
        for lang in ["ko", "en"] {
            let link = html
                .split(r#"href=""#)
                .skip(1)
                .filter_map(|s| s.split_once('"').map(|(url, _)| url))
                .find(|url| url.starts_with("/staff/?") && url.contains(&format!("lang={lang}")))
                .expect("language link");
            let translated = owner.get(link).await?.expect_status(200);
            assert_eq!(translated.header("content-language"), Some(lang));
            let text = translated.text()?;
            assert!(
                text.contains("Note 4") && !text.contains("Note 2") && !text.contains("Calendar")
            );
        }

        // The old selection of the renamed note is stale. The next note
        // still completes, using the same transition as the individual form.
        let redirect = owner
            .post_form(bulk, &[("selected", "3:1"), ("selected", "4:1")])
            .await?
            .expect_status(303);
        let receipt = owner
            .get(redirect.header("location").unwrap())
            .await?
            .expect_status(200);
        assert!(receipt.text()?.contains(r#"data-code="stale_version""#));
        assert!(receipt.text()?.contains(r#"data-code="completed""#));
        assert_eq!(
            reader.get("/pending/3/").await?.expect_status(200).json()?["name"],
            "Calendar"
        );
        for path in ["/work/2/", "/work/4/"] {
            let entry = reader.get(path).await?.expect_status(200).json()?;
            assert_eq!(entry["resolved"], true);
            assert_eq!(entry["seq"], 2);
        }
    }
    site.close().await;
    Ok(())
}

// Equal SQL identifiers alone cannot make Actor::key_for accept a different
// Rust account marker.
struct OtherMember;
impl Entity for OtherMember {
    const TABLE: &'static str = Member::TABLE;
    const COLUMNS: &'static [&'static str] = Member::COLUMNS;
}

#[test]
fn the_actor_type_is_checked_at_assembly_and_not_persisted_in_history() -> Result<()> {
    type Editor = Member;
    type Author = Option<Ref<Editor>>;

    #[derive(Model)]
    #[model(name = "notes.Submission", table = "submission")]
    #[schema(fields(id, title))]
    struct Submission {
        id: Key<Self>,
        title: String,
        #[column(from_actor,on_delete=Restrict)]
        author: Author,
    }
    impl Policy for Submission {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
    }

    #[derive(Model)]
    #[model(name = "notes.Submission", table = "submission")]
    struct Rebound {
        id: Key<Self>,
        title: String,
        #[column(from_actor,on_delete=Restrict)]
        author: Option<Ref<OtherMember>>,
    }

    let root = tempfile::tempdir()?;
    let site = |accounts| {
        App::new("Submissions")
            .mount(Resource::<Submission>::new().api("/submissions/"))
            .accounts(accounts)
            .project(root.path())
    };
    let original = site(Accounts::username().user_model::<Member>())?;
    let first = original.migrations().make()?.unwrap();
    let saved = std::fs::read(&first)?;
    let changed = Accounts::username().user_model::<OtherMember>();
    assert!(matches!(site(changed.clone()), Err(Error::Schema(_))));
    let rebound = App::new("Submissions")
        .accounts(changed)
        .model::<Rebound>()
        .project(root.path())?;
    assert!(rebound.migrations().make()?.is_none());
    assert_eq!(std::fs::read(first)?, saved);
    Ok(())
}

#[test]
fn projecting_an_account_requires_its_marker_even_without_from_actor() -> Result<()> {
    #[derive(Model)]
    #[model(name = "notes.Directory", table = "directory")]
    #[schema(fields(id, editor(fields(username))))]
    struct Directory {
        id: Key<Self>,
        #[column(on_delete=Restrict)]
        editor: Ref<Member>,
        // A storage reference does not ask for account projection or binding.
        #[column(on_delete=Restrict)]
        previous: Option<Ref<OtherMember>>,
    }
    impl Policy for Directory {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
    }

    let root = tempfile::tempdir()?;
    let site = |accounts| {
        App::new("Directory")
            .accounts(accounts)
            .mount(Resource::<Directory>::new().read_only().api("/directory/"))
            .project(root.path())
    };
    site(Accounts::username().user_model::<Member>())?;
    assert!(matches!(
        site(Accounts::username().user_model::<OtherMember>()),
        Err(Error::Schema(_))
    ));
    Ok(())
}
