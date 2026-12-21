//! This integration crate owns neither Article nor the Policy trait.
//! A local marker chooses the rules of this site without wrapping Article.
use board_app::Article;
use nuages::prelude::*;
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

    fn restrict(&self, _: Option<&Actor>, fields: &mut FieldAccess<Self>) {
        if self.published {
            fields.hide(Self::REVIEW_NOTE);
        }
        if self.title == "Sky draft" {
            fields.hide(Self::PUBLISHED);
        }
    }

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
        .filter(Article::PUBLISHED.eq(true))
        .page(ctx.page()?)
        .await?;
    ctx.json(posts)
}

fn press() -> App {
    let articles = Resource::<Article, MySite>::new()
        .name("press.stories")
        .api("/stories/")
        .filter_by(Article::PUBLISHED)
        .list_view("press.released", "/released/", released)
        .action(RELEASE, "release", |_| {
            Ok(vec![Article::PUBLISHED.set(true)])
        });
    #[cfg(feature = "html")]
    let articles = articles
        .pages("/news/")
        .article_layout()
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
{% block main %}<article>Press · {{ article.title }}</article>
{% if article.author is defined or article.review_note is defined %}unexpected field{% endif %}
{% endblock %}"#,
        )
}

#[tokio::test]
async fn the_project_policy_applies_to_templates_json_custom_views_and_writes() -> Result<()> {
    let root = tempfile::Builder::new().rand_bytes(24).tempdir()?;
    let project = press().project(root.path())?;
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
    assert!(draft.get("author").is_none());
    // Board's default policy allows authors to edit their own drafts. The
    // press site only allows the explicit release action, even for staff.
    desk.patch_json(&detail, json!({"version":1,"content":"change"}))
        .await?
        .expect_status(403);
    desk.post_json("/stories/", create("Sky draft"))
        .await?
        .expect_status(201);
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
    assert_eq!(
        reader.get(&detail).await?.expect_status(200).json()?,
        public
    );
    for path in ["/stories/", "/archive/"] {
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
