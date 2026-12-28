use super::{Request, requests, sign_in, start};
use nuages::prelude::*;
use serde_json::json;

const DAILY: &str = "/front/pages/daily/";
const EXPORT: &str = "/front/pages/download/";
const REVIEW: &str = "/front/pages/review/";
const ARCHIVE: &str = "/front/pages/archive/";

async fn daily(mut view: ListView<Request>) -> Result<Response> {
    let count = view.objects().count().await?;
    let records = view.objects().page(view.page()?).await?;
    if let Some(first) = records.items.first() {
        let id = first["id"].as_str().ok_or(Error::Internal)?.parse()?;
        if view.get(id).await? != first {
            return Err(Error::Internal);
        }
    }
    let download = view.url_for_query(
        "admin_front_page_download",
        &[],
        &[("page", &view.page()?.to_string())],
    )?;
    let review = view.url_for_query("admin_front_page_review", &[], &[("sort", "-headline")])?;
    view.template(
        "desk/daily.html",
        json!({"records":records,"count":count,"download":download,"review":review}),
    )
}

fn desk() -> Resource<Request> {
    Resource::new()
        .name("clinic.front")
        .read_only()
        .admin(
            Admin::at("/front/")
                .column(Request::ID)
                .column(Request::TITLE)
                .column(Request::NOTE)
                .search(Request::TITLE)
                .filter_by(Request::TITLE)
                .sortable(Request::TITLE),
        )
        .page_size(1)
        .narrow(|_| Request::TITLE.ne("Outside".into()))
        .with_schema(
            Schema::new()
                .field(Request::TITLE, FieldOptions::new().alias("headline"))
                .computed_text("copy", "Copy", &["headline"], |data| {
                    Some(data["headline"].as_str()?.to_owned())
                }),
        )
        .admin_list_page("review", "Review <desk>", "desk/review.html")
        .admin_page_for(
            "archive",
            "Archive",
            Request::can_manage,
            |view| async move {
                Response::json_attachment("archive.json", view.objects().page(view.page()?).await?)
            },
        )
        .admin_page("daily", "Daily <desk>", daily)
        .admin_page("download", "Download", |view| async move {
            let page = view.objects().page(view.page()?).await?;
            Response::json_attachment("desk.json", page)
        })
}

#[tokio::test]
async fn templates_and_downloads_use_the_selected_columns_and_the_same_row_policy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site = App::new("Clinic")
        .mount(requests())
        .mount(desk())
        .admin_site("/staff/")
        .template_in(
            "desk",
            "review.html",
            r#"<h1>{{ heading }}</h1><form action="{{ urls.listing|local_url }}"></form>
            <a href="{{ urls.admin|local_url }}">Main</a>
            {% for row in records %}{{ row.record.headline }} {{ row.record.note }}{% endfor %}
            {% if next_url %}<a rel="next" href="{{ next_url|local_url }}">Next</a>{% endif %}
            <a hreflang="en" href="{{ urls.en|local_url }}">English</a>
            {% for p in admin_pages %}{{ p.url|local_url }}{% endfor %}"#,
        )
        .template_in(
            "desk",
            "daily.html",
            r#"<a href="{{ page.download|local_url }}">{{ page.count }}</a>
           <a href="{{ page.review|local_url }}">Review</a>
           {% for item in page.records.items %}{{ item.headline }} {{ item.note }}{% endfor %}"#,
        );
    let app = start(dir.path(), site).await?;
    let mut editor = sign_in(&app, "supervisor", true).await?;
    let mut observer = sign_in(&app, "auditor", false).await?;
    for (title, accepted) in [("One <today>", false), ("Two", true), ("Outside", false)] {
        editor
            .post_json(
                "/api/requests/",
                json!({"title":title,"accepted":accepted,"note":"private"}),
            )
            .await?
            .expect_status(201);
    }
    app.client().get(DAILY).await?.expect_status(401);
    app.client().get(REVIEW).await?.expect_status(401);
    for path in ["/front/", "/staff/", REVIEW] {
        for (user, allowed) in [(&mut editor, true), (&mut observer, false)] {
            let reply = user.get(path).await?.expect_status(200);
            let html = reply.text()?.replace("&#x2f;", "/");
            assert!(html.contains(REVIEW));
            assert_eq!(html.contains(ARCHIVE), allowed);
        }
    }
    observer.get(ARCHIVE).await?.expect_status(403);
    assert_eq!(
        editor.get(ARCHIVE).await?.expect_status(200).json()?["items"][0]["headline"],
        "Two"
    );

    // Follow the generated pager, rather than reconstructing the URL. Search,
    // sort and language switches must stay on this named list.
    let shown = observer
        .get(&format!("{REVIEW}?q=o&sort=-headline"))
        .await?
        .expect_status(200);
    let html = shown.text()?.replace("&#x2f;", "/").replace("&amp;", "&");
    assert!(html.contains("Review &lt;desk&gt;") && html.contains("Two"));
    assert!(html.contains(&format!(r#"action="{REVIEW}""#)) && html.contains(r#"href="/front/""#));
    let link = |marker: &str| {
        html.split_once(marker)
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap()
    };
    let next = link(r#"rel="next" href=""#);
    assert!(
        next.starts_with(REVIEW)
            && next.contains("page=2")
            && next.contains("sort=-headline")
            && next.contains("q=o")
    );
    let page = observer.get(next).await?.expect_status(200);
    assert!(page.text()?.contains("One &lt;today&gt;") && !page.text()?.contains("private"));
    assert!(!page.text()?.contains(r#"rel="next""#));
    let en = link(r#"hreflang="en" href=""#);
    assert!(
        en.starts_with(REVIEW)
            && en.contains("lang=en")
            && en.contains("q=o")
            && en.contains("sort=-headline")
    );
    observer.get(en).await?.expect_status(200);
    let filtered = editor
        .get(&format!("{REVIEW}?headline=Two"))
        .await?
        .expect_status(200);
    assert!(filtered.text()?.contains("Two") && !filtered.text()?.contains("private"));
    observer
        .get(&format!("{REVIEW}?sort=note"))
        .await?
        .expect_status(400);
    editor.post_form(REVIEW, &[]).await?.expect_status(405);

    let page = observer.get("/front/").await?.expect_status(200);
    let html = page.text()?.replace("&#x2f;", "/");
    assert!(html.contains("Daily &lt;desk&gt;") && html.contains(DAILY) && html.contains(EXPORT));
    let page = observer
        .get(&format!("{DAILY}?page=2"))
        .await?
        .expect_status(200);
    let html = page.text()?.replace("&#x2f;", "/");
    assert!(html.contains("One &lt;today&gt;") && !html.contains("private"));
    assert!(html.contains(&format!("{REVIEW}?sort=-headline")));
    assert!(html.contains(&format!("{EXPORT}?page=2\">2</a>")));
    let file = observer
        .get(&format!("{EXPORT}?page=2"))
        .await?
        .expect_status(200);
    assert_eq!(file.header("content-type"), Some("application/json"));
    assert_eq!(
        file.header("content-disposition"),
        Some("attachment; filename=\"desk.json\"")
    );
    assert_eq!(file.header("cache-control"), Some("private, no-store"));
    assert_eq!(
        file.json()?,
        json!({"page":2,"has_next":false,"items":[{"id":"1","headline":"One <today>"}]})
    );
    let row = editor.get(EXPORT).await?.expect_status(200).json()?;
    assert_eq!(row["items"], json!([{"id":"2","headline":"Two"}]));
    assert_eq!(row["has_next"], true);
    let row = editor
        .get(&format!("{EXPORT}?page=2"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(row["items"][0]["note"], "private");
    observer
        .get(&format!("{DAILY}?page=0"))
        .await?
        .expect_status(400);
    observer
        .get(&format!("{EXPORT}?fields=note"))
        .await?
        .expect_status(400);
    editor.post_form(DAILY, &[]).await?.expect_status(405);
    editor.post_form(EXPORT, &[]).await?.expect_status(405);
    assert!(
        editor.get("/openapi.json").await?.json()?["paths"]
            .get(EXPORT)
            .is_none()
    );
    Ok(())
}

#[test]
fn custom_routes_need_a_local_admin_and_safe_distinct_names() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for resource in [
        Resource::new()
            .read_only()
            .api("/api/")
            .admin_page("daily", "Day", daily),
        desk().admin_page("daily", "Duplicate", daily),
        desk().admin_list_page("daily", "Duplicate", "admin.html"),
        requests().admin_list_page("missing", "Missing", "absent.html"),
        desk().admin_page("../other", "Other", daily),
        desk().admin_page("{org}", "Organization", daily),
        desk().admin_page("valid", "  ", daily),
    ] {
        assert!(matches!(
            App::new("Clinic")
                .accounts(Accounts::username())
                .mount(resource)
                .project(dir.path()),
            Err(Error::Schema(_))
        ));
    }
    for name in [
        "../desk.json",
        "desk\r\nX-Test: injected.json",
        "desk.html",
        "a\"b.json",
    ] {
        assert!(Response::json_attachment(name, json!([])).is_err());
    }
    Ok(())
}
