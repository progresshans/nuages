//! Exercise the same project construction used by the CLI's check command.
use super::{Item, items, start};
use nuages::prelude::*;
use serde_json::json;

#[test]
fn checks_keep_independent_registration_errors_and_only_safe_context() -> Result<()> {
    let root = tempfile::tempdir()?;
    let broken = |reverse| {
        let app = App::new("private diagnostic value")
            .module("stock", |app| {
                app.add_check(Check::warning(
                    "stock.catalog",
                    "The public catalog is disabled.",
                    "Review the selected sales channel.",
                ))
            })
            .module("stock", |app| app)
            .connections(0)
            .body_limit(0);
        let first = route("billing.orders", "/billing//orders/");
        let second = route("inventory.stock", "/inventory//stock/");
        let app = if reverse {
            app.route(second).route(first)
        } else {
            app.route(first).route(second)
        };
        app.route(route("private", "/bad?credential=DO_NOT_LOG"))
            .route(route("one", "/same/"))
            .route(route("two", "/same/"))
    };
    let record = |reverse| serde_json::to_value(broken(reverse).diagnostics(root.path()));
    let issues = record(false)?;
    assert_eq!(issues, record(false)?);
    for values in [issues, record(true)?] {
        let data = values.to_string();
        for private in [
            "DO_NOT_LOG",
            "private diagnostic value",
            env!("CARGO_MANIFEST_DIR"),
        ] {
            assert!(!data.contains(private));
        }
        let all = values.as_array().unwrap();
        assert_eq!(
            all.iter()
                .filter(|v| v["code"] == "nuages.app.setting")
                .count(),
            2
        );
        for subject in ["billing.orders", "inventory.stock"] {
            let issue = all.iter().find(|v| v["subject"] == subject).unwrap();
            assert_eq!(issue["code"], "nuages.route.path");
            assert_eq!(issue["severity"], "error");
            assert_eq!(issue["location"]["file"], "diagnostics.rs");
            assert!(issue["location"]["line"].as_u64().unwrap() > 0);
            assert!(!issue["hint"].as_str().unwrap().is_empty());
        }
        let conflict = all
            .iter()
            .find(|v| v["code"] == "nuages.route.method")
            .unwrap();
        assert_eq!(conflict["related"]["file"], "diagnostics.rs");
        assert!(all.iter().any(|v| v["code"] == "nuages.module.name"));
        assert!(
            all.iter()
                .any(|v| v["code"] == "stock.catalog" && v["severity"] == "warning")
        );
    }
    assert!(broken(false).project(root.path()).is_err());
    assert!(root.path().read_dir()?.next().is_none());
    Ok(())
}

#[test]
fn application_and_module_checks_have_distinct_startup_and_deployment_scopes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site = || {
        App::new("Catalog")
            .add_check(Check::warning(
                "shop.empty",
                "Catalog disabled.",
                "Select an inventory source.",
            ))
            .module("exports", |app| {
                app.add_check(
                    Check::error(
                        "exports.target",
                        "Missing export target.",
                        "Choose a delivery provider.",
                    )
                    .deploy_only(),
                )
            })
    };
    site().project(dir.path())?;
    let offline = site().diagnostics(dir.path());
    assert_eq!(offline.len(), 1);
    assert_eq!(offline[0].code(), "shop.empty");
    assert!(!offline[0].is_error());
    let failure = site().add_check(Check::error(
        "shop.currency",
        "Unknown currency.",
        "Configure the shop currency.",
    ));
    assert!(
        matches!(failure.project(dir.path()),Err(Error::Schema(message)) if message.contains("shop.currency"))
    );
    assert!(
        App::new("Catalog")
            .add_check(Check::warning(
                "nuages.fake",
                "App declaration.",
                "Choose an app namespace."
            ))
            .project(dir.path())
            .is_err()
    );
    Ok(())
}

fn route(name: &str, path: &str) -> Route {
    Route::get(
        name,
        path,
        || json!({"type":"boolean"}),
        |ctx| async move { ctx.json(true) },
    )
    .public()
}

fn check(app: App, lines: &[u32], details: &[&str]) {
    let root = tempfile::tempdir().unwrap();
    let Err(Error::Schema(reason)) = app.project(root.path()) else {
        panic!("expected a registration diagnostic")
    };
    for line in lines {
        assert!(
            reason.contains(&format!("diagnostics.rs:{line}")),
            "{reason}"
        );
    }
    for detail in details {
        assert!(reason.contains(detail), "{reason}");
    }
    assert!(
        !reason.contains(env!("CARGO_MANIFEST_DIR")) && !reason.contains("routes/diagnostics.rs"),
        "{reason}"
    );
    assert!(root.path().read_dir().unwrap().next().is_none());
}

#[test]
fn conflicts_point_to_both_application_callers_after_namespace_resolution() {
    for (one, two) in [
        (route("hello", "/first/"), route("hello", "/second/")),
        (route("first", "/shared/"), route("second", "/shared/")),
        (
            route("first", "/items/{id}/"),
            route("second", "/items/{code}/"),
        ),
    ] {
        let first = line!() + 1;
        let app = App::new("Sites").module("catalog", |app| app.route(one));
        let second = line!() + 1;
        let app = app.route(two);
        check(app, &[first, second], &["first", "second"]);
    }
    let catalog = items("catalog.items").api("/items/");
    let first = line!() + 1;
    let app = App::new("Sites").mount(catalog);
    let explicit = route("catalog.items_list", "/explicit/");
    let second = line!() + 1;
    let app = app.route(explicit);
    check(
        app,
        &[first, second],
        &["catalog.items_list", "/items/", "/explicit/"],
    );

    let first = line!() + 1;
    let app = App::new("Sites").mount(items("catalog.items").api("/a/"));
    let second = line!() + 1;
    let app = app.mount(items("catalog.items").api("/b/"));
    check(app, &[first, second], &["catalog.items"]);
}

#[test]
fn overrides_cannot_duplicate_an_operation_or_silently_miss_its_target() {
    let first = line!() + 1;
    let app = App::new("Sites").mount(items("catalog.items").api("/a/").operation_prefix("books"));
    let second = line!() + 1;
    let app = app.route(route("books_list", "/b/"));
    check(
        app,
        &[first, second],
        &["operationId", "books_list", "/a/", "/b/"],
    );

    let resource = || items("catalog.items").api("/a/");
    let first = line!() + 1;
    let app = App::new("Sites").mount(resource().operation_id("detail", "bookDetails"));
    let second = line!() + 1;
    let app = app.mount(
        items("other.items")
            .api("/b/")
            .operation_id("list", "bookDetails"),
    );
    check(app, &[first, second], &["bookDetails", "/a/{id}/", "/b/"]);

    for invalid in [
        resource().operation_prefix(""),
        resource().operation_prefix("shop..items"),
        resource().operation_id("list", "bad name"),
        resource().operation_id("create", "createPost"),
        resource()
            .operation_id("list", "first")
            .operation_id("list", "second"),
    ] {
        let call = line!() + 1;
        let app = App::new("Sites").mount(invalid);
        check(app, &[call], &["catalog.items", "operation"]);
    }
}

#[test]
fn declaration_errors_identify_the_operation_model_or_form_and_bad_field() {
    let broken = route("bad_route", "/missing//segment/");
    let site = line!() + 1;
    let app = App::new("Sites").route(broken);
    check(app, &[site], &["bad_route"]);

    let resource = items("catalog.inventory")
        .api("/stock/")
        .with_schema(Schema::new().field(Item::TITLE, FieldOptions::new().alias("id")));
    let site = line!() + 1;
    let app = App::new("Sites").mount(resource);
    check(app, &[site], &["catalog.Item", "title"]);

    let form = Form::new()
        .field(Input::text("badge"))
        .field(Input::integer("badge"));
    let view = FormView::new(
        "entry",
        form,
        || json!({"type":"boolean"}),
        |ctx, _| async move { ctx.json(true) },
    )
    .api("/entry/");
    let site = line!() + 1;
    let app = App::new("Sites").form(view);
    check(app, &[site], &["entry", "badge"]);

    let site = line!() + 1;
    let app = App::new("Sites").mount(Resource::<Item>::new().api("/items/"));
    check(app, &[site], &["catalog.Item", "accounts"]);
}

#[tokio::test]
async fn developer_locations_are_absent_from_public_descriptions_and_handler_failures() -> Result<()>
{
    let public = route("visible", "/visible/");
    // Filtered HTML endpoints must not introduce a false route collision.
    let page = Route::page("visible", "/visible/", |_| async {
        Response::html(200, "Page".into())
    });
    let failure = Route::get(
        "failure",
        "/fail/",
        || json!({"type":"boolean"}),
        |_| async { Err(Error::Schema("private setup in diagnostics.rs:123".into())) },
    )
    .public();
    let app = App::new("Sites")
        .route(page)
        .route(public)
        .route(failure)
        .api_only();
    let (_root, app) = start(app).await?;
    let mut client = app.client();
    client.get("/visible/").await?.expect_status(200);
    let doc = client.get("/openapi.json").await?.expect_status(200);
    assert!(!doc.text()?.contains("diagnostics.rs"));
    let error = client.get("/fail/").await?.expect_status(500);
    assert!(!error.text()?.contains("diagnostics.rs") && !error.text()?.contains("private setup"));
    app.close().await;
    Ok(())
}
