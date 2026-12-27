//! A second reader with neither Board's field names nor its action slug.
use super::*;
use nuages::Editorial;

const RELEASE: Action = Action::named("news.release");

#[derive(Model)]
#[model(name = "news.Notice", table = "news_notice", audit = Required)]
#[schema(fields(
    id,
    headline,
    copy,
    memo,
    owner(fields(id, username)),
    published(read_only),
    ready(read_only),
    version
))]
struct Notice {
    id: Key<Self>,
    headline: String,
    copy: String,
    memo: Option<String>,
    #[column(from_actor, on_delete = Restrict)]
    owner: Ref<User>,
    // A separate legacy export flag. This is never the publication status.
    #[column(default = true)]
    published: bool,
    #[column(default = false)]
    ready: bool,
    version: Revision,
}

impl Policy for Notice {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }

    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(Actor::is_staff) {
            fields.hide(Self::OWNER);
            fields.hide(Self::MEMO);
        }
        if actor.is_some_and(|actor| actor.can("news.hide_summary")) {
            fields.deny_aggregate(Self::READY);
        }
        fields
    }

    const FIELD_MASKS: &'static [FieldMask<Self>] = &[
        Self::COPY.hide_if(|row, _| row.headline == "Withheld"),
        Self::READY.hide_if(|row, _| row.headline == "Withheld"),
    ];

    fn can_create(actor: &Actor) -> bool {
        actor.is_staff()
    }

    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        actor.is_staff() && action == RELEASE && !self.ready
    }
}

fn reader() -> Editorial<Notice> {
    Editorial::new(Notice::HEADLINE, Notice::COPY)
        .byline(Notice::OWNER)
        .aside(Notice::MEMO)
        .publication(Notice::READY, RELEASE)
}

#[test]
fn invalid_roles_fail_when_the_app_is_assembled() -> Result<()> {
    let root = tempfile::tempdir()?;
    let notices = || Resource::<Notice>::new().pages("/news/");
    for invalid in [
        notices().editorial(reader()), // No release action.
        notices().editorial(Editorial::new(Notice::HEADLINE, Notice::COPY).aside(Notice::COPY)),
        notices().editorial(Editorial::new(Notice::HEADLINE, Notice::COPY).byline(Notice::ID)),
        notices().editorial(Editorial::new(Notice::HEADLINE, Notice::COPY).aside(Notice::READY)),
        notices()
            .editorial(Editorial::new(Notice::HEADLINE, Notice::COPY))
            .with_schema(Schema::new().field(Notice::COPY, FieldOptions::new().write_only())),
    ] {
        let site = App::new("News")
            .accounts(Accounts::username())
            .mount(invalid);
        assert!(matches!(site.project(root.path()), Err(Error::Schema(_))));
    }
    Ok(())
}

#[tokio::test]
async fn roles_use_projected_aliases_and_count_only_visible_statuses() -> Result<()> {
    let resource = Resource::<Notice>::new()
        .editorial(reader())
        .name("news.notices")
        .pages("/news/")
        .api("/api/news/")
        .with_schema(
            Schema::new()
                .field(Notice::HEADLINE, FieldOptions::new().alias("subject"))
                .field(Notice::COPY, FieldOptions::new().alias("body"))
                .field(Notice::MEMO, FieldOptions::new().alias("remark"))
                .field(Notice::OWNER, FieldOptions::new().alias("writer"))
                .field(Notice::READY, FieldOptions::new().alias("released")),
        )
        .filter_by(Notice::PUBLISHED)
        .filter_by(Notice::READY)
        .action(RELEASE, "release", |_| Ok(vec![Notice::READY.set(true)]))
        .admin(
            Admin::at("/desk/")
                .column(Notice::HEADLINE)
                .column(Notice::READY)
                .action(RELEASE),
        );
    let app = App::new("News")
        .accounts(Accounts::username())
        .mount(resource)
        .test()
        .await?;
    let mut editor = sign_in(&app, "publisher", true).await?;
    let first = editor
        .post_json(
            "/api/news/",
            json!({
                "subject":"Spring <fair>", "body":"Sunny & warm", "remark":"private marker"
            }),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(first["writer"]["username"], "publisher");
    assert_eq!(first["published"], true);
    assert_eq!(first["released"], false);
    editor
        .post_json(
            "/api/news/",
            json!({
                "subject":"Withheld", "body":"hidden text"
            }),
        )
        .await?
        .expect_status(201);
    let mut guest = app.client();
    for url in ["/news/", "/news/1/"] {
        let page = guest.get(url).await?.expect_status(200);
        let html = page.text()?;
        assert!(html.contains("Spring &lt;fair&gt;") && html.contains("Sunny &amp; warm"));
        assert!(!html.contains("private marker") && !html.contains("publisher"));
        assert!(!html.contains("hidden text"));
    }
    let private = editor.get("/news/1/").await?.expect_status(200);
    assert!(private.text()?.contains("private marker") && private.text()?.contains("publisher"));
    let masked = editor.get("/news/2/").await?.expect_status(200);
    assert!(!masked.text()?.contains("hidden text"));
    let queue = editor.get("/desk/?lang=en").await?.expect_status(200);
    let html = queue.text()?;
    assert!(html.contains("Drafts <strong>1</strong>"));
    assert!(html.contains("Publish") && html.contains("release"));
    let restricted = app.test_user("reporter").await?;
    app.auth()?
        .provision_staff(restricted.id(), "readers", "news.hide_summary")
        .await?;
    let mut viewer = restricted.login().await?;
    let no_count = viewer.get("/desk/?lang=en").await?.expect_status(200);
    assert!(!no_count.text()?.contains("Drafts <strong>"));
    assert!(no_count.text()?.contains("Spring &lt;fair&gt;"));
    let released = editor
        .post_json("/api/news/1/release/", json!({"version":1}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(released["released"], true);
    let guest_view = guest.get("/api/news/1/").await?.expect_status(200).json()?;
    assert_eq!(guest_view["body"], "Sunny & warm");
    assert!(guest_view.get("writer").is_none() && guest_view.get("remark").is_none());
    let updated = editor.get("/desk/?lang=en").await?.expect_status(200);
    assert!(updated.text()?.contains("Drafts <strong>0</strong>"));
    app.close().await
}
