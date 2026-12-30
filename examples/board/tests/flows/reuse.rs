//! This integration crate owns neither Article nor the Policy trait.
//! A local marker chooses the rules of this site without wrapping Article.
use board_app::Article;
use nuages::{data::assert_queries, prelude::*};
use serde_json::json;

struct MySite;
const RELEASE: Action = Action::named("press.release");

impl Policy<MySite> for Article {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(|user| user.can(RELEASE.name())) {
            Filter::all()
        } else {
            Self::PUBLISHED.eq(true)
        }
    }

    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        fields.hide(Self::AUTHOR);
        fields
    }

    const FIELD_MASKS: &'static [FieldMask<Self>] = &[
        Self::REVIEW_NOTE.hide_when(Self::PUBLISHED),
        Self::PUBLISHED.hide_if(|row, _| row.title == "Sky draft"),
    ];

    fn can_admin(actor: &Actor) -> bool {
        actor.can(RELEASE.name())
    }

    fn can_create(actor: &Actor) -> bool {
        actor.can(RELEASE.name())
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        action == RELEASE && actor.can(RELEASE.name()) && !self.published
    }
}

async fn released(ctx: ListView<Article, MySite>) -> Result<Response> {
    let posts = ctx
        .objects()
        .filter_expr(Article::PUBLISHED.eq(true))
        .page(ctx.page()?)
        .await?;
    ctx.json(posts)
}

fn press() -> App {
    let articles = Resource::<Article, MySite>::new()
        .name("press.stories")
        .api("/stories/")
        .search(Article::TITLE)
        .search(Article::REVIEW_NOTE)
        .filter_by(Article::PUBLISHED)
        .view(Route::list("press.released", "/released/", released))
        .action(RELEASE, "release", |_| {
            Ok(vec![Article::PUBLISHED.set(true)])
        });
    #[cfg(feature = "html")]
    let articles = articles
        .pages("/news/")
        .editorial(
            nuages::Editorial::new(Article::TITLE, Article::CONTENT)
                .byline(Article::AUTHOR)
                .aside(Article::REVIEW_NOTE)
                .publication(Article::PUBLISHED, RELEASE),
        )
        .admin(Admin::at("/review/"))
        .detail_template("press/detail.html");

    App::new("Press")
        .accounts(Accounts::username())
        .mount(articles)
        .template("admin.html", "{{ draft_count }}")
        .mount(
            Resource::<Article, MySite>::new()
                .name("press.archive")
                .narrow(|_| Article::PUBLISHED.eq(true))
                .narrow(|_| Article::TITLE.contains("Sky"))
                .read_only()
                .api("/archive/"),
        )
        .template(
            "press/detail.html",
            r#"{% extends "base.html" %}
{% block main %}<article>Press · {{ record.title }}</article>
{% if record.author is defined or record.review_note is defined %}unexpected field{% endif %}
{% endblock %}"#,
        )
}

projection!(Headline for Article { title as caption });
projection!(Byline for Article { author as _writer });

async fn named_reports(
    mut report: Command,
    draft: Key<Article>,
    published: Key<Article>,
) -> Result<()> {
    let ids = [draft, published, draft, Key::new(i64::MAX)?];
    assert!(matches!(
        assert_queries(0, report.get_many(&Article::query(), &ids)).await,
        Err(Error::Forbidden)
    ));
    // Board's default policy cannot substitute for the host's policy.
    assert!(matches!(
        report.resource::<Article>("press.stories"),
        Err(Error::Forbidden)
    ));
    let reporter = report.actor().key_for::<User>().unwrap();
    let mut stories = report.resource_for::<Article, MySite>("press.stories")?;
    assert_eq!(stories.count().await?, 2);
    let mut hidden = stories.refine(Filter::all()).select::<Byline>();
    assert!(matches!(
        assert_queries(0, hidden.get_many(&ids)).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        assert_queries(0, stories.aggregate_with(|a| a.author.count())).await,
        Err(Error::Forbidden)
    ));
    let by_reporter = Article::AUTHOR.belongs_to(reporter).expr().coalesce(false);
    let mut filtered = stories
        .refine(Filter::all())
        .exclude_expr(by_reporter.eq(true));
    assert!(matches!(
        assert_queries(0, filtered.count()).await,
        Err(Error::Forbidden)
    ));
    // NULL is a non-match for exclude, while the published row's hidden
    // input must still be removed before counting or looking up a key.
    let mut unmarked = stories.exclude(|a| a.review_note.eq(Some("other".into())));
    assert_eq!(unmarked.aggregate(Article::ID.count()).await?, 1);
    assert_eq!(unmarked.one().await?["id"], json!(draft));
    let rows = unmarked.select::<Headline>().get_many(&ids).await?;
    assert_eq!(rows[0].as_ref().unwrap().caption, "Sky draft");
    assert!(rows[1].is_none() && rows[2].is_some() && rows[3].is_none());
    let mut archive = report.resource_for::<Article, MySite>("press.archive")?;
    assert_eq!(archive.count().await?, 1);
    let rows = archive.get_many(&ids).await?;
    assert_eq!(rows[1].as_ref().unwrap()["id"], json!(published));
    assert!(rows[0].is_none() && rows[2].is_none() && rows[3].is_none());
    report.commit().await
}

#[tokio::test]
async fn the_project_policy_applies_to_templates_json_custom_views_and_writes() -> Result<()> {
    let root = tempfile::Builder::new().rand_bytes(24).tempdir()?;
    let project = press().model::<Article>().project(root.path())?;
    let warning = project
        .diagnostics()
        .iter()
        .find(|check| check.code() == "nuages.model.restricted")
        .unwrap();
    assert_eq!(warning.reports(), &["press.archive", "press.stories"]);
    assert!(warning.to_string().contains("transaction.resource_for"));
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = root
        .path()
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(Error::Internal)?;
    let user = app.auth()?.create_user("reporter", password).await?;
    app.auth()?
        .provision_staff(user.id, "press", RELEASE.name())
        .await?;
    let mut desk = app.client();
    desk.post_json(
        "/api/auth/login/",
        json!({"username":"reporter","password":password}),
    )
    .await?
    .expect_status(200);
    let create = |title| json!({"title":title,"content":"Story","review_note":"private marker"});
    let draft = desk
        .post_json("/stories/", create("Sky <report>"))
        .await?
        .expect_status(201)
        .json()?;
    let id = draft["id"].as_str().unwrap();
    let detail = format!("/stories/{id}/");
    assert_eq!(draft["review_note"], "private marker");
    assert_eq!(
        desk.get("/stories/?q=marker")
            .await?
            .expect_status(200)
            .json()?["items"],
        json!([draft])
    );
    assert!(draft.get("author").is_none());
    // Board's default policy allows authors to edit their own drafts. The
    // press site only allows the explicit release action, even for staff.
    desk.patch_json(&detail, json!({"version":1,"content":"change"}))
        .await?
        .expect_status(403);
    let remaining = desk
        .post_json("/stories/", json!({"title":"Sky draft","content":"Story"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(remaining.get("review_note"), Some(&serde_json::Value::Null));
    // Two drafts exist. Only the status of the first is visible, so
    // neither the boolean filter nor the admin count may include the other.
    assert_eq!(
        desk.get("/stories/?published=false")
            .await?
            .expect_status(200)
            .json()?["items"],
        json!([draft])
    );
    #[cfg(feature = "html")]
    assert_eq!(desk.get("/review/").await?.expect_status(200).text()?, "1");
    // The desk can read drafts, but every archive restriction must hold.
    assert_eq!(
        desk.get("/archive/").await?.expect_status(200).json()?["items"],
        json!([])
    );
    let mut reader = app.client();
    reader.get(&detail).await?.expect_status(404);
    assert_eq!(
        reader.get("/archive/").await?.expect_status(200).json()?["items"],
        json!([])
    );

    let public = desk
        .post_json(&format!("{detail}release/"), json!({"version":1}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(public["published"], true);
    assert!(public.get("review_note").is_none() && public.get("author").is_none());
    named_reports(
        app.snapshot_for(user.key_for::<User>().unwrap()).await?,
        remaining["id"].as_str().unwrap().parse()?,
        id.parse()?,
    )
    .await?;
    // The memo remains in storage. It can no longer match a public search.
    assert_eq!(
        reader
            .get("/stories/?q=marker")
            .await?
            .expect_status(200)
            .json()?["items"],
        json!([])
    );
    assert_eq!(
        reader.get(&detail).await?.expect_status(200).json()?,
        public
    );
    for path in ["/stories/", "/stories/?q=Sky", "/archive/"] {
        assert_eq!(
            reader.get(path).await?.expect_status(200).json()?["items"],
            json!([public])
        );
    }
    assert_eq!(
        desk.get("/released/").await?.expect_status(200).json()?["items"],
        json!([public])
    );
    #[cfg(feature = "html")]
    {
        assert_eq!(desk.get("/review/").await?.expect_status(200).text()?, "0");
        let page = reader
            .get(&format!("/news/{id}/"))
            .await?
            .expect_status(200);
        let html = page.text()?;
        assert!(html.contains("Press · Sky &lt;report&gt;"));
        assert!(!html.contains("unexpected field") && !html.contains("private marker"));
    }
    app.close().await;
    Ok(())
}

#[test]
fn a_single_application_cannot_mix_policy_sites_for_one_model() {
    let combined = press().mount(
        Resource::<Article>::new()
            .name("other.catalog")
            .api("/other/")
            .read_only(),
    );
    assert!(
        matches!(combined.project("."),Err(Error::Schema(reason)) if reason.contains("policy"))
    );
}

// A second host uses only model grants. It never wraps the shared Article.
struct Newsroom;
impl Policy<Newsroom> for Article {
    const STAFF_PERMISSIONS: bool = true;
}

#[tokio::test]
async fn host_selected_staff_policy_is_shared_by_fixtures_and_operator_grants() -> Result<()> {
    use Permission::{Add, View};
    struct Other;
    impl Policy<Other> for Article {
        const STAFF_PERMISSIONS: bool = true;
    }
    let root = tempfile::tempdir()?;
    let p = App::new("Newsroom")
        .accounts(Accounts::username())
        .mount(
            Resource::<Article, Newsroom>::new()
                .name("news.articles")
                .api("/news/"),
        )
        .project(root.path())?;
    p.migrations().make()?;
    p.migration_command("apply").await?;
    let app = p.start().await?;
    assert!(matches!(
        app.test_staff_for::<Article, Other>("reporter", &[View])
            .await,
        Err(Error::Invalid(_))
    ));
    let user = app
        .test_staff_for::<Article, Newsroom>("reporter", &[View])
        .await?;
    let auth = app.auth()?;
    let mut client = user.login().await?;
    let post = json!({"title":"New edition","content":"Lead"});
    client
        .post_json("/news/", post.clone())
        .await?
        .expect_status(403);
    assert!(matches!(
        auth.set_model_permissions_for::<Article, Other>(user.id(), &[View, Add])
            .await,
        Err(Error::Invalid(_))
    ));
    auth.set_model_permissions_for::<Article, Newsroom>(user.id(), &[View, Add])
        .await?;
    let mut editor = user.login().await?;
    editor.post_json("/news/", post).await?.expect_status(201);
    let visible = editor.get("/news/").await?.expect_status(200).json()?;
    assert_eq!(visible["items"][0]["title"], "New edition");
    auth.set_model_permissions_for::<Article, Newsroom>(user.id(), &[])
        .await?;
    let mut viewer = user.login().await?;
    assert_eq!(
        viewer.get("/news/").await?.expect_status(200).json()?["items"],
        json!([])
    );
    app.close().await;
    Ok(())
}
