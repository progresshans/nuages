//! A reusable staff notice board. The host chooses its database, accounts,
//! administration home and who receives each grant.
use nuages::prelude::*;

mod acknowledgment;
pub use acknowledgment::ACKNOWLEDGMENTS;

#[cfg(feature = "french")]
mod french;

pub const NOTICES: &str = "desk.notices";

#[derive(Model)]
#[model(name = "desk.Notice", table = "desk_notice")]
#[schema(fields(id, title, body, published, version))]
pub struct Notice {
    pub id: Key<Self>,
    #[column(label = "제목")]
    pub title: String,
    #[column(label = "본문", multiline)]
    pub body: String,
    #[column(label = "게시 여부", default = false)]
    pub published: bool,
    pub version: Revision,
}

impl Policy for Notice {
    const STAFF_PERMISSIONS: bool = true;
}

/// The original notice resource, summary and administration screens.
pub fn notices(app: App) -> App {
    app.modules([notice_module()])
}

/// The host can add this dependency after installing [notices].
pub fn acknowledgments() -> AppModule {
    AppModule::new("desk.acknowledgments", acknowledgment::install).requires("desk")
}

/// Declare the dependent module first. Resolution installs the owner once.
pub fn install(app: App) -> App {
    app.modules([acknowledgments(), notice_module()])
}

fn notice_module() -> AppModule {
    AppModule::new("desk", |app| {
        let app = app.commands().management(
            "desk.summary",
            &["username"],
            "Count staff notices visible to an existing operator",
            async |app, args| summary(app, args[0]).await,
        );
        #[cfg(feature = "french")]
        let app = app.locale(french::translations());
        let body = FieldOptions::new().trim();
        #[cfg(feature = "html")]
        let body = body.widget("desk/body.html");
        let notices = Resource::<Notice>::new()
            .name(NOTICES)
            .api("/api/notices/")
            .with_schema(
                Schema::new()
                    .field(Notice::TITLE, FieldOptions::new().trim())
                    .field(Notice::BODY, body)
                    .field(
                        Notice::PUBLISHED,
                        FieldOptions::new()
                            .help("게시한 공지도 열람 권한이 있는 직원에게만 표시됩니다."),
                    ),
            )
            .search(Notice::TITLE)
            .filter_by(Notice::PUBLISHED);
        #[cfg(feature = "html")]
        let app = app
            .template_in("desk", "body.html", include_str!("body.html"))
            .template_in("desk", "summary.html", include_str!("summary.html"))
            .asset("desk", "summary.css", include_bytes!("summary.css"));
        #[cfg(feature = "html")]
        let notices = notices
            .admin(
                Admin::at("/admin/notices/")
                    .history_with_names()
                    .label("직원 공지")
                    .group("운영")
                    .column(Notice::TITLE)
                    .column(Notice::BODY)
                    .column(Notice::PUBLISHED)
                    .search(Notice::TITLE)
                    .search(Notice::BODY)
                    .filter(Notice::PUBLISHED)
                    .sortable(Notice::TITLE),
            )
            .admin_page("summary", "공지 현황", overview);
        app.mount(notices)
    })
}

// Never open another connection for a summary inside the admin snapshot.
enum Notices<'a> {
    Local(&'a mut Command),
    #[cfg(feature = "html")]
    Admin(&'a ListView<Notice>),
}

impl Notices<'_> {
    async fn count(&mut self, filter: Filter<Notice>) -> Result<i64> {
        match self {
            Self::Local(report) => {
                report
                    .resource::<Notice>(NOTICES)?
                    .filter(filter)
                    .count()
                    .await
            }
            #[cfg(feature = "html")]
            Self::Admin(view) => view.objects().filter(filter).count().await,
        }
    }

    async fn counts(mut self) -> Result<(i64, i64, i64)> {
        let total = self.count(Filter::all()).await?;
        let published = self.count(Notice::PUBLISHED.eq(true)).await?;
        Ok((total, published, total - published))
    }
}

async fn summary(app: &nuages::Application, username: &str) -> Result<()> {
    let operator = app
        .auth()?
        .find_user(username)
        .await?
        .key_for::<User>()
        .ok_or(Error::Forbidden)?;
    let mut report = app.snapshot_for(operator).await?;
    if !report.actor().can_model::<Notice>(Permission::View) {
        return Err(Error::Forbidden);
    }
    let (total, published, drafts) = Notices::Local(&mut report).counts().await?;
    report.commit().await?;
    println!("total={total} published={published} drafts={drafts}");
    Ok(())
}

#[cfg(feature = "html")]
async fn overview(view: ListView<Notice>) -> Result<Response> {
    let (total, published, drafts) = Notices::Admin(&view).counts().await?;
    let list = "desk.admin_notices_list";
    view.template(
        "desk/summary.html",
        serde_json::json!({
            "total":total, "published":published, "drafts":drafts,
            "all_url":view.url_for(list, &[])?,
            "published_url":view.url_for_query(list, &[], &[("published", "true")])?,
            "drafts_url":view.url_for_query(list, &[], &[("published", "false")])?,
            "french":cfg!(feature = "french") && view.language() == "fr"
        }),
    )
}
