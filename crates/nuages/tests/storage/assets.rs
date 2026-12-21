//! Two reusable apps share a layout but own different partials.
use nuages::prelude::*;
use serde_json::json;

fn page() -> App {
    App::new("Shows").route(
        Route::page("schedule", "/shows/", |ctx: Context| async move {
            ctx.template("agenda/detail.html", json!({"title":"<Opening>"}))
        })
        .public(),
    )
}

#[tokio::test]
async fn app_partials_are_relative_and_project_overrides_are_local() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = page()
        .template("agenda/card.html", "<b>{{ page.title }}</b>")
        .template_in("agenda", "card.html", "Original card")
        .template_in("press", "card.html", "<i>{{ page.title }}</i>")
        .template("base.html", "{% extends 'nuages/base.html' %}{% block brand %}Festival{% endblock %}")
        .template_in("agenda", "layout.html", "{% extends 'base.html' %}{% block main %}Schedule{% endblock %}")
        .template_in("agenda", "detail.html",
            "{% extends './layout.html' %}{% block main %}{{ super() }}{% include './card.html' %}{% include 'press/card.html' %}{% endblock %}")
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let response = app.client().get("/shows/").await?.expect_status(200);
    let html = response.text()?;
    assert!(html.contains("Festival"));
    assert!(html.contains("Schedule"));
    assert!(html.contains("<b>&lt;Opening&gt;</b>"));
    assert!(html.contains("<i>&lt;Opening&gt;</i>"));
    assert!(!html.contains("Original card"));
    app.close().await;
    Ok(())
}

#[test]
fn invalid_or_duplicate_names_fail_only_when_templates_are_loaded() -> Result<()> {
    let root = tempfile::tempdir()?;
    for invalid in [
        page()
            .template_in("agenda", "one", "a")
            .template_in("agenda", "one", "b"),
        page().template_in("nuages", "base.html", "inaccessible"),
        page().template_in("agenda", "../press/card.html", "outside"),
        page().template("nuages/base.html", "override"),
    ] {
        assert!(matches!(
            invalid.project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    page()
        .template_in("agenda", "bad.html", "{%")
        .api_only()
        .project(root.path())?;
    Ok(())
}

const STYLE: &[u8] = b"body {background:url('../icons/door.png')}";

fn venue() -> App {
    App::new("Venue")
        .accounts(Accounts::username())
        .route(Route::page("poster","/poster/", |ctx: Context| async move {
            let image = ctx.asset_url("venue/icons/door.png")?;
            ctx.template("venue/poster.html", json!({"image":image}))
        }).public())
        .template_in("venue","poster.html",
            "<link rel=stylesheet href=\"{{ asset_url('venue/css/site.css') }}\"><img src=\"{{ page.image|local_url }}\">")
}

fn site(icon: &'static [u8]) -> App {
    venue()
        .asset("venue", "css/site.css", STYLE)
        .asset("venue", "icons/door.png", icon)
        .asset("press", "css/site.css", b".press{}")
}

#[tokio::test]
async fn a_bundle_preserves_relative_urls_without_versioning_unrelated_apps() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = site(b"door").project(root.path())?;
    let css = project.asset_url("venue/css/site.css")?;
    let image = project.asset_url("venue/icons/door.png")?;
    let press = project.asset_url("press/css/site.css")?;
    let shuffled = venue()
        .asset("press", "css/site.css", b".press{}")
        .asset("venue", "icons/door.png", b"door")
        .asset("venue", "css/site.css", STYLE)
        .project(root.path())?;
    assert_eq!(shuffled.asset_url("venue/css/site.css")?, css);
    let changed = site(b"new icon").project(root.path())?;
    assert_ne!(changed.asset_url("venue/css/site.css")?, css);
    assert_eq!(changed.asset_url("press/css/site.css")?, press);
    let absolute = url::Url::parse(&format!("https://example.test{css}")).unwrap();
    assert_eq!(absolute.join("../icons/door.png").unwrap().path(), image);

    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.client();
    let html = client.get("/poster/").await?.expect_status(200);
    assert!(html.text()?.contains(&css));
    assert!(html.text()?.replace("&#x2f;", "/").contains(&image));
    assert_eq!(html.header("cache-control"), Some("private, no-store"));
    let style = client.get(&css).await?.expect_status(200);
    assert_eq!(style.bytes(), STYLE);
    assert_eq!(
        style.header("content-type"),
        Some("text/css; charset=utf-8")
    );
    assert!(style.header("cache-control").unwrap().contains("immutable"));
    assert!(style.header("set-cookie").is_none());
    let head = client
        .raw("HEAD", &image, &[], &[])
        .await?
        .expect_status(200);
    assert!(head.bytes().is_empty());
    assert_eq!(head.header("content-type"), Some("image/png"));
    let core = client.get("/static/nuages.css").await?.expect_status(200);
    assert_eq!(core.header("cache-control"), Some("private, no-store"));
    let missing = client
        .get(&changed.asset_url("venue/css/site.css")?)
        .await?
        .expect_status(404);
    assert_eq!(missing.header("cache-control"), Some("private, no-store"));
    assert!(
        !project.describe()["paths"]
            .as_object()
            .unwrap()
            .contains_key(&css)
    );
    app.close().await;

    let api = site(b"door").api_only().project(root.path())?;
    assert!(matches!(
        api.asset_url("venue/css/site.css"),
        Err(Error::NotFound)
    ));
    let app = api.start().await?;
    let mut client = app.client();
    client.get(&css).await?.expect_status(404);
    client.get("/static/nuages.css").await?.expect_status(404);
    app.close().await;
    Ok(())
}

#[test]
fn paths_are_checked_before_exposing_or_collecting_assets() -> Result<()> {
    let root = tempfile::tempdir()?;
    for path in [
        "../mail",
        "/etc",
        "icons//file",
        ".env",
        r"icons\file",
        "x%20y",
        "NUL.txt",
        "x/",
    ] {
        assert!(matches!(
            page().asset("app", path, b"").project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    for invalid in [
        page().asset("nuages", "site.css", b""),
        page()
            .asset("app", "site.css", b"a")
            .asset("app", "site.css", b"b"),
        page()
            .asset("app", "theme", b"a")
            .asset("app", "theme/file", b"b"),
        page()
            .asset("app", "Icons/a.png", b"a")
            .asset("app", "icons/b.png", b"b"),
    ] {
        assert!(matches!(
            invalid.project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}
