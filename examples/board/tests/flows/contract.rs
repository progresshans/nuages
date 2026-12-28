//! The consumer only imports the public Nuages API. These checks cover the
//! declared surface and the router that serves it, without an external server.
use std::{fs, process::Command};

use nuages::prelude::*;
use serde_json::{Value, json};
use tempfile::tempdir;

#[test]
fn board_commands_inspect_the_project_without_creating_a_database() -> Result<()> {
    let root = tempdir()?;
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_board"))
            .current_dir(root.path())
            .env("NUAGES_BIND", "unused-for-declarations")
            .env("NUAGES_ORIGIN", "https://board.example")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    run(&["check"]);
    let spec: Value = serde_json::from_slice(&run(&["describe"]))?;
    let configured = board_app::app()
        .origin("https://board.example")
        .project(root.path())?;
    assert_eq!(spec, configured.describe());
    let access: Value = serde_json::from_slice(&run(&["schema", "access"]))?;
    assert_eq!(access, serde_json::to_value(configured.access_plan())?);
    let article = &access["board.Article"];
    assert_eq!(article["direct"], false);
    assert_eq!(article["audit_required"], true);
    assert_eq!(article["reports"], json!(["board.articles", "board.cards"]));
    assert!(!spec.to_string().contains("audit_required"));
    assert_eq!(
        spec["components"]["securitySchemes"]["session"]["name"],
        "__Host-nuages"
    );
    assert!(!run(&["schema", "init", "Article"]).is_empty());
    assert!(fs::read_dir(root.path())?.next().is_none());
    Ok(())
}

#[test]
fn board_compares_migration_files_without_database_configuration_or_writes() -> Result<()> {
    let root = tempdir()?;
    let preview = || {
        Command::new(env!("CARGO_BIN_EXE_board"))
            .current_dir(root.path())
            .env("DATABASE_URL", "")
            .args(["migrations", "make", "--dry-run"])
            .output()
    };
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_board"))
            .current_dir(root.path())
            // Even reading DATABASE_URL as a required configuration would fail.
            .env("DATABASE_URL", "")
            .args(["migrations", "check"])
            .output()
    };

    let project = board_app::app().project(root.path())?;
    project.check()?;
    let draft = preview()?;
    assert!(
        draft.status.success(),
        "{}",
        String::from_utf8_lossy(&draft.stderr)
    );
    let diff: Value = serde_json::from_slice(&draft.stdout)?;
    assert_eq!(diff, serde_json::to_value(project.migrations().preview()?)?);
    assert_eq!(diff["id"], 1);
    assert!(
        diff["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["model"] == "board.Article" && c["op"] == "create_table")
    );
    let missing = check()?;
    assert!(!missing.status.success());
    let diagnostic = String::from_utf8_lossy(&missing.stderr);
    assert!(
        diagnostic.contains("board.Article") && diagnostic.contains("accounts"),
        "{diagnostic}"
    );
    assert!(fs::read_dir(root.path())?.next().is_none());

    let file = project.migrations().make()?.unwrap();
    let bytes = fs::read(&file)?;
    let current = check()?;
    let no_change = preview()?;
    assert!(no_change.status.success());
    assert!(serde_json::from_slice::<Value>(&no_change.stdout)?.is_null());
    assert!(
        current.status.success(),
        "{}",
        String::from_utf8_lossy(&current.stderr)
    );
    assert_eq!(fs::read(&file)?, bytes);

    fs::write(&file, b"{")?;
    project.check()?;
    assert!(!check()?.status.success());
    assert!(!preview()?.status.success());
    assert_eq!(fs::read(&file)?, b"{");
    assert_eq!(fs::read_dir(file.parent().unwrap())?.count(), 1);
    assert_eq!(fs::read_dir(root.path())?.count(), 1);
    Ok(())
}

fn has_parameter(operation: &Value, location: &str, name: &str) -> bool {
    operation["parameters"].as_array().is_some_and(|params| {
        params
            .iter()
            .any(|p| p["name"] == name && p["in"] == location)
    })
}

fn request(operation: &Value) -> &Value {
    &operation["requestBody"]["content"]["application/json"]["schema"]
}

fn response<'a>(operation: &'a Value, status: &str) -> &'a Value {
    &operation["responses"][status]["content"]["application/json"]["schema"]
}

fn assert_board_operations(paths: &Value) {
    for (path, method, name) in [
        ("/api/articles/", "get", "articles_list"),
        ("/api/articles/", "post", "articles_create"),
        ("/api/articles/{id}/", "get", "articles_detail"),
        ("/api/articles/{id}/", "patch", "articles_update"),
        ("/api/articles/{id}/", "delete", "articles_delete"),
        ("/api/articles/{id}/publish/", "post", "articles_publish"),
        ("/api/mine/", "get", "mine"),
        ("/api/cards/", "get", "cards_list"),
        ("/api/cards/{id}/", "get", "cards_detail"),
    ] {
        assert_eq!(paths[path][method]["operationId"], name, "{method} {path}");
    }
    assert!(paths["/api/cards/"].get("post").is_none());
}

#[test]
fn input_output_and_revision_contracts_follow_the_registered_board() -> Result<()> {
    let root = tempdir()?;
    let api = board_app::app().project(root.path())?.describe();
    let paths = &api["paths"];
    assert_board_operations(paths);
    let posts = &paths["/api/articles/"];
    let detail = &paths["/api/articles/{id}/"];
    let action = &paths["/api/articles/{id}/publish/"]["post"];
    let list = &posts["get"];
    for name in ["q", "page", "published"] {
        assert!(has_parameter(list, "query", name));
    }
    for operation in [&posts["post"], &detail["patch"], &detail["delete"], action] {
        assert!(has_parameter(operation, "header", "X-CSRF-Token"));
        assert!(has_parameter(operation, "header", "Origin"));
        assert_eq!(operation["security"], json!([{"session":[]}]));
        assert!(operation["responses"]["409"].is_object());
    }
    let create = request(&posts["post"]);
    assert_eq!(create["additionalProperties"], false);
    for key in ["id", "author", "published", "version"] {
        assert!(create["properties"].get(key).is_none());
    }
    for key in ["title", "content"] {
        assert!(create["required"].as_array().unwrap().contains(&json!(key)));
    }
    assert_eq!(create["properties"]["title"]["maxLength"], 120);
    let item = response(&detail["get"], "200");
    assert_eq!(item["properties"]["id"]["type"], "string");
    assert_eq!(
        item["properties"]["author"]["properties"]["username"]["type"],
        "string"
    );
    assert_eq!(
        item["properties"]["author"]["properties"]["id"]["type"],
        "string"
    );
    assert_eq!(
        item["properties"]["review_note"]["type"],
        json!(["string", "null"])
    );
    assert!(
        !item["required"]
            .as_array()
            .is_some_and(|items| items.contains(&json!("review_note")))
    );
    assert_eq!(response(&posts["post"], "201"), item);
    assert_eq!(response(list, "200")["properties"]["items"]["items"], *item);
    assert_eq!(
        response(&paths["/api/mine/"]["get"], "200"),
        response(list, "200")
    );
    let patch = request(&detail["patch"]);
    assert_eq!(patch["required"], json!(["version"]));
    assert_eq!(patch["properties"]["version"]["type"], "integer");
    assert!(patch["properties"].get("published").is_none());
    assert_eq!(request(action)["required"], json!(["version"]));
    assert!(has_parameter(&detail["delete"], "query", "version"));
    assert!(detail["delete"].get("requestBody").is_none());
    assert!(
        detail["delete"]["responses"]["204"]
            .get("content")
            .is_none()
    );
    let signup = request(&paths["/api/auth/signup/"]["post"]);
    assert!(
        signup["required"]
            .as_array()
            .unwrap()
            .contains(&json!("password_confirm"))
    );
    assert_eq!(signup["properties"]["password"]["writeOnly"], true);
    assert!(signup["properties"].get("staff").is_none());
    assert!(paths.get("/articles/").is_none());
    assert!(paths.get("/admin/articles/").is_none());
    assert!(paths.get("/openapi.json").is_none());
    let cover = paths.get("/api/articles/{id}/cover/");
    assert_eq!(cover.is_some(), cfg!(feature = "images"));
    if let Some(cover) = cover {
        assert!(cover["post"]["requestBody"]["content"]["multipart/form-data"].is_object());
        assert!(has_parameter(&cover["delete"], "query", "version"));
        assert!(
            paths
                .as_object()
                .unwrap()
                .values()
                .any(|p| p["get"]["responses"]["200"]["content"]["image/png"].is_object())
        );
    }
    Ok(())
}

#[tokio::test]
async fn api_only_serves_its_description_and_omits_html_routes() -> Result<()> {
    let root = tempdir()?;
    const FRONT: &str = "https://editor.example";
    let project = board_app::app()
        .cors(FRONT, &["board.articles_list"], &[])
        // Only the original mount creates articles, so this alias remains unique.
        .cors(
            FRONT,
            &["articles_create"],
            &["Content-Type", "X-CSRF-Token"],
        )
        .mount(
            Resource::<board_app::Article>::new()
                .name("v2.articles")
                .read_only()
                .api("/api/v2/articles/"),
        )
        .api_only()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("plan").await?;
    assert!(!project.database_path().expect("local SQLite").exists());
    project.migration_command("apply").await?;
    let application = project.start().await?;
    let mut client = application.client();
    let spec = client
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(spec, project.describe());
    assert_board_operations(&spec["paths"]);
    assert_eq!(
        spec["paths"]["/api/v2/articles/"]["get"]["operationId"],
        "v2.articles_list"
    );
    let allowed = client
        .raw("GET", "/api/articles/", &[("origin", FRONT)], &[])
        .await?
        .expect_status(200);
    assert_eq!(allowed.header("access-control-allow-origin"), Some(FRONT));
    let v2 = client
        .raw("GET", "/api/v2/articles/", &[("origin", FRONT)], &[])
        .await?
        .expect_status(200);
    assert_eq!(v2.header("access-control-allow-origin"), None);
    let preflight = client
        .raw(
            "OPTIONS",
            "/api/articles/",
            &[
                ("origin", FRONT),
                ("access-control-request-method", "POST"),
                (
                    "access-control-request-headers",
                    "Content-Type, X-CSRF-Token",
                ),
            ],
            &[],
        )
        .await?
        .expect_status(204);
    assert_eq!(preflight.header("access-control-allow-origin"), Some(FRONT));
    for path in [
        "/",
        "/auth/login/",
        "/admin/articles/",
        "/articles/",
        "/static/nuages.css",
        "/api/articles",
    ] {
        client.get(path).await?.expect_status(404);
    }
    let list = client
        .get("/api/articles/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(list, json!({"items":[],"page":1,"has_next":false}));
    let login = client.get("/api/mine/").await?.expect_status(401);
    assert!(login.header("www-authenticate").is_some());
    assert_eq!(
        login.header("content-type"),
        Some("application/problem+json")
    );
    assert_eq!(login.json()?["code"], "login_required");
    let options = client
        .raw("OPTIONS", "/api/articles/", &[], &[])
        .await?
        .expect_status(204);
    let allow = options.header("allow").unwrap();
    for method in ["GET", "HEAD", "OPTIONS", "POST"] {
        assert!(allow.split(',').any(|m| m.trim() == method));
    }
    assert!(
        client
            .raw("HEAD", "/api/articles/", &[], &[])
            .await?
            .expect_status(200)
            .bytes()
            .is_empty()
    );
    application.close().await;
    Ok(())
}

#[tokio::test]
async fn invalid_writes_fail_before_credentials_are_processed() -> Result<()> {
    let root = tempdir()?;
    let project = board_app::app().body_limit(128).project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let application = project.start().await?;
    let mut client = application.client();
    let token = client.csrf().await?;
    let origin = "http://127.0.0.1:8000";
    let headers = [
        ("origin", origin),
        ("x-csrf-token", token.as_str()),
        ("content-type", "application/json"),
    ];
    let login = "/api/auth/login/";
    for body in [
        br#"{"username":"a","username":"b"}"#.as_slice(),
        br#"{"x":{"key":1,"k\u0065y":2}}"#,
        br#"{"username": "#,
    ] {
        client
            .raw("POST", login, &headers, body)
            .await?
            .expect_status(400);
    }
    client
        .raw("POST", login, &headers, &[b' '; 129])
        .await?
        .expect_status(413);
    let mut plain = headers;
    plain[2].1 = "text/plain";
    client
        .raw("POST", login, &plain, b"{}")
        .await?
        .expect_status(415);
    let mut opaque = headers;
    opaque[0].1 = "null";
    client
        .raw("POST", login, &opaque, b"{}")
        .await?
        .expect_status(403);
    client
        .raw("GET", "/api/session/", &[("host", "other.example")], b"")
        .await?
        .expect_status(400);
    client.get("/api/session/").await?.expect_status(200);
    application.close().await;
    Ok(())
}

#[derive(Model)]
#[model(name = "catalog.Entry", table = "catalog_entry")]
#[schema(fields(id, title))]
struct Entry {
    id: Key<Entry>,
    title: String,
    internal: Option<String>,
}

impl Policy for Entry {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
}

fn entries(name: &'static str) -> Resource<Entry> {
    Resource::<Entry>::new()
        .name(name)
        .api("/v1/entries/")
        .read_only()
}

#[test]
fn read_only_resources_do_not_inherit_other_routes_or_new_fields() -> Result<()> {
    let root = tempdir()?;
    let app = App::new("Catalog").mount(entries("catalog.entries"));
    let spec = app.project(root.path())?.describe();
    let paths = &spec["paths"];
    assert!(paths.get("/api/auth/login/").is_none());
    assert!(spec["components"].get("securitySchemes").is_none());
    assert!(paths["/v1/entries/"].get("post").is_none());
    let item = response(&paths["/v1/entries/{id}/"]["get"], "200");
    assert!(item["properties"]["title"].is_object());
    assert!(item["properties"].get("internal").is_none());

    let collision = App::new("Catalog")
        .mount(entries("one"))
        .mount(entries("two"));
    assert!(matches!(
        collision.project(root.path()),
        Err(Error::Schema(_))
    ));
    assert!(fs::read_dir(root.path())?.next().is_none());
    Ok(())
}
