//! Template filters belong to the receiving application, including when
//! declared by an installed module. Their inputs are already projected.
use super::*;

fn page() -> App {
    App::new("Filters").route(
        Route::page("schedule", "/shows/", |ctx| async move {
            ctx.template("festival/detail", json!({"title":"<Jazz>", "rows":[2,3]}))
        })
        .public(),
    )
}

#[test]
fn api_only_ignores_template_configuration() -> Result<()> {
    let root = tempdir()?;
    let project = page()
        .template_filter("local_url", |s: String| Ok(s))
        .template_filter("not an identifier", |s: String| Ok(s))
        .api_only()
        .project(root.path())?;
    assert!(project.describe()["paths"].get("/shows/").is_none());
    Ok(())
}

#[cfg(feature = "html")]
#[test]
fn filter_diagnostics_identify_both_modules_without_echoing_invalid_values() -> Result<()> {
    let root = tempdir()?;
    let configure = || {
        page()
            .module("festival", |app| {
                app.template_filter("program", |s: String| Ok(s))
            })
            .module("press", |app| {
                app.template_filter("program", |s: String| Ok(s))
            })
            .template_filter("private/invalid", |s: String| Ok(s))
            .template_filter("1bad", |s: String| Ok(s))
            .template_filter("safe", |s: String| Ok(s))
            .template_filter("upper", |s: String| Ok(s))
            .template_filter("local_url", |s: String| Ok(s))
            .template_filter("asset_url", |s: String| Ok(s))
            .template_filter("local_number", |s: String| Ok(s))
            .template_filter("nuages_helper", |s: String| Ok(s))
    };
    let issues = configure().diagnostics(root.path());
    let json = serde_json::to_value(&issues)?;
    assert!(!json.to_string().contains("private/invalid"));
    let duplicate = json
        .as_array()
        .unwrap()
        .iter()
        .find(|issue| issue["code"] == "nuages.template_filter.duplicate")
        .unwrap();
    assert_eq!(duplicate["subject"], "program");
    assert_eq!(duplicate["location"]["file"], "filters.rs");
    assert_eq!(duplicate["related"]["file"], "filters.rs");
    assert_ne!(duplicate["location"]["line"], duplicate["related"]["line"]);
    for protected in [
        "safe",
        "upper",
        "local_url",
        "asset_url",
        "local_number",
        "nuages_helper",
    ] {
        assert!(
            json.as_array().unwrap().iter().any(|issue| {
                issue["code"] == "nuages.template_filter.reserved" && issue["subject"] == protected
            }),
            "{protected}"
        );
    }
    assert_eq!(
        issues
            .iter()
            .filter(|i| i.code() == "nuages.template_filter.name")
            .count(),
        2
    );
    assert!(matches!(
        configure().project(root.path()),
        Err(Error::Schema(_))
    ));
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn typed_filters_are_local_and_preserve_escaping_and_error_boundaries() -> Result<()> {
    let app = page()
        .template_in(
            "festival",
            "detail",
            "{{ page.title|caption }} ({{ page.rows|sum_seats }})",
        )
        .module("festival", |app| {
            app.template_filter("caption", |title: String| Ok(format!("<em>{title}</em>")))
                .template_filter("sum_seats", |rows: Vec<u32>| Ok(rows.iter().sum::<u32>()))
        })
        .test()
        .await?;
    let response = app.client().get("/shows/").await?.expect_status(200);
    let html = response.text()?;
    assert!(html.contains("&lt;em&gt;&lt;Jazz&gt;") && html.ends_with("(5)"));
    assert!(!html.contains("<em>") && !html.contains("<Jazz>"));
    app.close().await?;

    let other = page()
        .template_filter("caption", |value: String| Ok(value))
        .template("festival/detail", "{{ page.title|caption }}")
        .template_filter("invalid", |_: String| -> Result<String> {
            Err(Error::Schema("private failure".into()))
        })
        .template("broken", "{{ page|invalid }}")
        .route(
            Route::page("broken", "/broken/", |ctx| async move {
                ctx.template("broken", "private value")
            })
            .public(),
        )
        .template("wrong", "{{ page|caption }}")
        .route(
            Route::page("wrong", "/wrong/", |ctx| async move {
                ctx.template("wrong", vec!["private value"])
            })
            .public(),
        )
        .test()
        .await?;
    let mut client = other.client();
    assert_eq!(
        client.get("/shows/").await?.expect_status(200).text()?,
        "&lt;Jazz&gt;"
    );
    for path in ["/broken/", "/wrong/"] {
        let error = client.get(path).await?.expect_status(500);
        let text = error.text()?;
        assert!(!text.contains("private value") && !text.contains("private failure"));
    }
    other.close().await
}
