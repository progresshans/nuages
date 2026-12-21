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
