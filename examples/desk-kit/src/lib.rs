//! A reusable staff notice board. The host chooses its database, accounts,
//! administration home and who receives each grant.
use nuages::prelude::*;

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

/// Install once in the host application. Published notices are still internal.
pub fn install(app: App) -> App {
    app.module("desk", |app| {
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

async fn summary(app: &nuages::Application, username: &str) -> Result<()> {
    let operator = app
        .auth()?
        .find_user(username)
        .await?
        .key_for::<User>()
        .ok_or(Error::Forbidden)?;
    let mut cmd = app.command(operator).await?;
    if !cmd.actor().can_model::<Notice>(Permission::View) {
        return Err(Error::Forbidden);
    }
    let total = cmd.resource::<Notice>(NOTICES)?.count().await?;
    let published = cmd
        .resource::<Notice>(NOTICES)?
        .filter(Notice::PUBLISHED.eq(true))
        .count()
        .await?;
    cmd.commit().await?;
    println!(
        "total={total} published={published} drafts={}",
        total - published
    );
    Ok(())
}

#[cfg(feature = "html")]
async fn overview(view: ListView<Notice>) -> Result<Response> {
    // The admin page checks admission and keeps both counts on its snapshot.
    let total = view.objects().count().await?;
    let published = view
        .objects()
        .filter(Notice::PUBLISHED.eq(true))
        .count()
        .await?;
    let list = "desk.admin_notices_list";
    view.template(
        "desk/summary.html",
        serde_json::json!({
            "total":total, "published":published, "drafts":total - published,
            "all_url":view.url_for(list, &[])?,
            "published_url":view.url_for_query(list, &[], &[("published", "true")])?,
            "drafts_url":view.url_for_query(list, &[], &[("published", "false")])?,
            "french":cfg!(feature = "french") && view.language() == "fr"
        }),
    )
}
