//! Service routes and named links, including links to a mounted resource.
mod defaults;
mod diagnostics;
mod filters;

use nuages::prelude::*;
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

async fn start(app: App) -> Result<(TempDir, Application)> {
    let root = tempdir()?;
    let project = app.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    Ok((root, project.start().await?))
}

const SHOW: &str = "/shows/{festival}/{stage}/{id}/";

fn show() -> Route {
    Route::get(
        "show",
        SHOW,
        || json!({"type":"object"}),
        |ctx: Context| async move {
            ctx.json(json!({
                "festival": ctx.param("festival")?,
                "stage": ctx.param("stage")?,
                "id": ctx.param("id")?,
                "day": ctx.query::<i64>("day")?,
                "open": ctx.query::<bool>("open")?,
                "tags": ctx.query::<Vec<&str>>("tag")?,
            }))
        },
    )
    .public()
    .slug("festival")
    .segment("stage")
    .query(QueryParam::integer("day").required())
    .query(QueryParam::boolean("open"))
    .query(QueryParam::text("tag").repeated())
}

#[tokio::test]
async fn a_named_link_round_trips_decoded_values_without_an_account() -> Result<()> {
    // The link editor accepts free text. The destination owns validation.
    let link = Route::get(
        "link",
        "/link/",
        || json!({"type":"string"}),
        |ctx: Context| async move {
            let stage = ctx.query::<&str>("stage")?.unwrap_or("서울 + %2F");
            let args = [("festival", "Jazz_Live-2"), ("stage", stage), ("id", "7")];
            let mut query = vec![("tag", "a+b & c"), ("open", "false"), ("tag", "live")];
            if let Some(day) = ctx.query::<&str>("day")? {
                query.push(("day", day));
            }
            ctx.json(ctx.url_for_query("show", &args, &query)?)
        },
    )
    .public()
    .query("day")
    .query("stage");
    let (_root, app) = start(App::new("Festival").route(show()).route(link)).await?;
    let mut guest = app.client();
    let url = guest
        .get("/link/?day=-1")
        .await?
        .expect_status(200)
        .json()?;
    let url = url.as_str().unwrap();
    let response = guest.get(url).await?.expect_status(200);
    assert!(response.header("set-cookie").is_none());
    assert_eq!(
        response.json()?,
        json!({
            "festival":"Jazz_Live-2","stage":"서울 + %2F","id":"7",
            "day":-1,"open":false,"tags":["a+b & c","live"]
        })
    );
    let head = guest.raw("HEAD", url, &[], &[]).await?.expect_status(200);
    assert!(head.bytes().is_empty());
    let one = guest
        .get("/shows/jazz/main/7/?day=0&tag=live")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(one["tags"], json!(["live"]));
    assert_eq!(one["open"], json!(null));

    for path in ["/link/", "/link/?day=no", "/link/?day=1&stage=a%2Fb"] {
        assert_eq!(guest.get(path).await?.status(), 400, "{path}");
    }
    for path in [
        "bad%20slug/main/7",
        "jazz/a%2Fb/7",
        "jazz/%2E%2E/7",
        "jazz/main/0",
    ] {
        let url = format!("/shows/{path}/?day=1");
        assert_eq!(guest.get(&url).await?.status(), 404, "{url}");
    }
    for query in [
        "tag=x",
        "day=9223372036854775808",
        "day=1&open=1",
        "day=1&%64ay=2",
        "day=1&extra=x",
    ] {
        let url = format!("/shows/jazz/main/7/?{query}");
        assert_eq!(guest.get(&url).await?.status(), 400, "{url}");
    }

    check_show_contract(
        &guest
            .get("/openapi.json")
            .await?
            .expect_status(200)
            .json()?,
    );
    app.close().await;
    Ok(())
}

fn check_show_contract(spec: &Value) {
    let get = &spec["paths"][SHOW]["get"];
    assert!(get.get("security").is_none());
    let param = |name: &str| {
        get["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .unwrap()
    };
    assert_eq!(param("festival")["schema"]["pattern"], "^[A-Za-z0-9_-]+$");
    assert_eq!(param("stage")["schema"]["not"]["enum"], json!([".", ".."]));
    assert_eq!(param("day")["required"], true);
    assert_eq!(param("day")["schema"]["format"], "int64");
    assert_eq!(param("open")["schema"]["type"], "boolean");
    let tag = param("tag");
    assert_eq!(tag["schema"]["type"], "array");
    assert_eq!(tag["style"], "form");
    assert_eq!(tag["explode"], true);
}

fn guide() -> Route {
    Route::page("guide", "/guide/{slug}/", |ctx: Context| async move {
        ctx.template(
            "guide.html",
            json!({
                "title":ctx.param("slug")?, "q":ctx.query::<&str>("q")?,
                "day":ctx.query::<i64>("day")?, "tags":ctx.query::<Vec<&str>>("tag")?
            }),
        )
    })
    .public()
    .slug("slug")
    .query("q")
    .query(QueryParam::integer("day").required())
    .query(QueryParam::text("tag").required().repeated())
}

#[tokio::test]
async fn uuid_links_reject_noncanonical_keys_for_services_and_resources() -> Result<()> {
    #[derive(Model)]
    #[model(name = "festival.Pass", table = "festival_pass")]
    #[schema(fields(id))]
    struct Pass {
        id: UuidKey<Self>,
    }
    impl Policy for Pass {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
    }

    // Reverse both routes using decoded input, without parsing the candidate
    // in the handler. The registered destination owns the key constraint.
    let links = Route::get(
        "links",
        "/links/{ticket}/",
        || json!({"type":"array"}),
        |ctx: Context| async move {
            let key = ctx
                .query::<&str>("candidate")?
                .unwrap_or(ctx.param("ticket")?);
            ctx.json([
                ctx.url_for("links", &[("ticket", key)]).ok(),
                ctx.url_for("passes_detail", &[("id", key)]).ok(),
            ])
        },
    )
    .public()
    .uuid("ticket")
    .query("candidate");
    let passes = Resource::<Pass>::new()
        .name("passes")
        .api("/passes/")
        .read_only();
    let (_root, app) = start(App::new("Festival").mount(passes).route(links)).await?;
    let mut guest = app.client();
    let id = "ed05a5ef-746c-44d8-a02c-2b312a1a214b";
    let url = format!("/links/{id}/");
    assert_eq!(
        guest.get(&url).await?.expect_status(200).json()?,
        json!([url, format!("/passes/{id}/")])
    );
    for candidate in [id.to_uppercase(), id.replace('-', ""), "7".to_owned()] {
        assert_eq!(
            guest
                .get(&format!("{url}?candidate={candidate}"))
                .await?
                .expect_status(200)
                .json()?,
            json!([null, null])
        );
    }
    app.close().await;
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn changing_the_page_language_preserves_required_and_repeated_filters() -> Result<()> {
    let (_root, app) = start(App::new("Festival").route(guide()).template(
        "guide.html",
        r#"
        <a href="{{ urls.en|local_url }}">English</a>
        <h1>{{ page.title }} {{ page.day }}</h1>{{ page.tags|join(",") }} {{ page.q }}
    "#,
    ))
    .await?;
    let mut guest = app.client();
    let page = guest
        .get("/guide/jazz/?day=-2&tag=a%26b&tag=c&q=%3Clive%3E&lang=ko")
        .await?
        .expect_status(200);
    assert!(
        page.header("content-type")
            .unwrap()
            .starts_with("text/html")
    );
    let href = page
        .text()?
        .split_once("href=\"")
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0
        .replace("&#x2f;", "/")
        .replace("&amp;", "&");
    let translated = guest.get(&href).await?.expect_status(200);
    assert_eq!(translated.header("content-language"), Some("en"));
    assert!(
        translated
            .text()?
            .contains("<h1>jazz -2</h1>a&amp;b,c &lt;live&gt;")
    );
    let spec = guest.get("/openapi.json").await?.json()?;
    assert!(spec["paths"].get("/guide/{slug}/").is_none());
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn public_access_is_per_route_and_api_only_omits_pages() -> Result<()> {
    let private = Route::get(
        "tickets",
        "/tickets/",
        || json!({"type":"array"}),
        |ctx: Context| async move { ctx.json(json!([])) },
    );
    let (_root, app) = start(
        App::new("Festival")
            .accounts(Accounts::username())
            .route(show())
            .route(guide())
            .route(private)
            .api_only(),
    )
    .await?;
    let mut guest = app.client();
    guest
        .get("/shows/jazz/main/7/?day=0")
        .await?
        .expect_status(200);
    guest
        .get("/guide/jazz/?day=0&tag=c")
        .await?
        .expect_status(404);
    guest.get("/tickets/").await?.expect_status(401);
    let spec = guest.get("/openapi.json").await?.json()?;
    assert_eq!(
        spec["paths"][SHOW]["get"]["security"],
        json!([{},{"session":[]}])
    );
    assert_eq!(
        spec["paths"]["/tickets/"]["get"]["security"],
        json!([{"session":[]}])
    );
    app.close().await;
    Ok(())
}

#[test]
fn ambiguous_arguments_and_public_writes_are_rejected_during_registration() -> Result<()> {
    let root = tempdir()?;
    let schema = || json!({"type":"object"});
    let post = Route::post("reserve", "/tickets/", schema, schema, |ctx| async move {
        ctx.json(json!({}))
    });
    for invalid in [
        post.public(),
        show().query("day"),
        show().query("lang"),
        show().segment("festival"),
        show().slug("missing"),
        show().uuid("stage"),
        show().uuid("id").uuid("id"),
        show().uuid("missing"),
    ] {
        let result = App::new("Festival")
            .accounts(Accounts::username())
            .route(invalid)
            .project(root.path());
        assert!(matches!(result, Err(Error::Schema(_))));
    }
    Ok(())
}

#[derive(Model)]
#[model(name = "catalog.Item", table = "catalog_item")]
#[schema(fields(id, title, page))]
struct Item {
    id: Key<Self>,
    title: String,
    page: bool,
}

impl Policy for Item {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
}

fn items(name: &'static str) -> Resource<Item> {
    Resource::new().name(name).read_only()
}

#[test]
fn mounting_a_second_projection_never_renames_published_operations() -> Result<()> {
    let root = tempdir()?;
    let posts = || {
        Resource::<Item>::new()
            .name("desk.posts")
            .api("/api/posts/")
            .action(Action::named("publish"), "publish", |_| {
                Ok(vec![Item::PAGE.set(true)])
            })
    };
    let cards = || items("reader.posts").api("/api/cards/");
    let site = || App::new("Desk").accounts(Accounts::username());
    let one = site().mount(posts()).project(root.path())?.describe();
    for app in [
        site().mount(posts()).mount(cards()),
        site().mount(cards()).mount(posts()).api_only(),
    ] {
        let both = app.project(root.path())?.describe();
        for (path, method, suffix) in [
            ("/api/posts/", "get", "list"),
            ("/api/posts/", "post", "create"),
            ("/api/posts/{id}/", "get", "detail"),
            ("/api/posts/{id}/", "patch", "update"),
            ("/api/posts/{id}/", "delete", "delete"),
            ("/api/posts/{id}/publish/", "post", "publish"),
        ] {
            let op = &one["paths"][path][method];
            assert_eq!(op["operationId"], format!("desk.posts_{suffix}"));
            assert_eq!(&both["paths"][path][method], op);
        }
        assert_eq!(
            both["paths"]["/api/cards/"]["get"]["operationId"],
            "reader.posts_list"
        );
    }
    // A pre-existing document can have a mix of qualified and short IDs.
    let pinned = posts()
        .operation_id("list", "desk.posts_list")
        .operation_prefix("posts")
        .operation_id("detail", "desk.posts_detail")
        .operation_id("publish", "publishPost");
    let doc = site()
        .mount(pinned)
        .mount(cards())
        .project(root.path())?
        .describe();
    let paths = &doc["paths"];
    assert_eq!(
        paths["/api/posts/"]["get"]["operationId"],
        "desk.posts_list"
    );
    assert_eq!(
        paths["/api/posts/{id}/"]["get"]["operationId"],
        "desk.posts_detail"
    );
    assert_eq!(paths["/api/posts/"]["post"]["operationId"], "posts_create");
    assert_eq!(
        paths["/api/posts/{id}/publish/"]["post"]["operationId"],
        "publishPost"
    );
    Ok(())
}

#[tokio::test]
async fn generated_route_names_preserve_namespaces_and_unique_operation_ids() -> Result<()> {
    let links = Route::get(
        "links",
        "/links/",
        || json!({"type":"array"}),
        |ctx: Context| async move {
            ctx.json([
                ctx.url_for("catalog.v1.items_list", &[])?,
                ctx.url_for("catalog.v2.items_detail", &[("id", "2")])?,
                ctx.url_for("board.articles_list", &[])?,
                ctx.url_for("articles_list", &[])?,
                ctx.url_for("items_list", &[]).unwrap_or_default(),
            ])
        },
    )
    .public();
    let site = App::new("Inventory")
        .mount(items("catalog.v2.items").api("/v2/"))
        .mount(items("board.articles").api("/articles/"))
        .mount(items("catalog.v1.items").api("/v1/"))
        .route(links);
    let (_root, app) = start(site).await?;
    let mut guest = app.client();
    assert_eq!(
        guest.get("/links/").await?.expect_status(200).json()?,
        json!(["/v1/", "/v2/2/", "/articles/", "/articles/", ""])
    );
    let spec = guest
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    for (base, id) in [
        ("/v1/", "catalog.v1.items_list"),
        ("/v2/", "catalog.v2.items_list"),
        ("/articles/", "board.articles_list"),
    ] {
        assert_eq!(spec["paths"][base]["get"]["operationId"], id);
        guest.get(base).await?.expect_status(200);
    }
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn generated_route_names_are_stable_for_guards_preflight_and_responses() -> Result<()> {
    const FRONT: &str = "https://store.example";
    const OTHER: &str = "https://archive.example";
    const NAME: &str = "catalog.v1.items_list";
    for second in [false, true] {
        let v1 = items("catalog.v1.items")
            .api("/v1/")
            .operation_prefix("legacy");
        let app = App::new("Catalog").cors(FRONT, &[NAME], &[]).middleware(
            Middleware::new(|request| async move {
                if request.route_pattern() == Some("/v1/") && request.route_name() != Some(NAME) {
                    return Err(Error::Forbidden);
                }
                Ok(())
            })
            .on_response(|request, _, headers| {
                if let Some(name) = request.route_name() {
                    headers.set("X-App-Route", name)?;
                }
                Ok(())
            }),
        );
        let app = if second {
            app.mount(items("catalog.v2.items").api("/v2/")).mount(v1)
        } else {
            app.mount(v1).cors(OTHER, &["items_list"], &[])
        };
        let (_root, app) = start(app).await?;
        let mut client = app.client();
        for method in ["GET", "HEAD"] {
            let reply = client
                .raw(method, "/v1/", &[("origin", FRONT)], &[])
                .await?
                .expect_status(200);
            assert_eq!(reply.header("x-app-route"), Some(NAME));
            assert_eq!(reply.header("access-control-allow-origin"), Some(FRONT));
            let preflight = client
                .raw(
                    "OPTIONS",
                    "/v1/",
                    &[("origin", FRONT), ("access-control-request-method", method)],
                    &[],
                )
                .await?
                .expect_status(204);
            assert_eq!(preflight.header("access-control-allow-origin"), Some(FRONT));
        }
        let spec = client
            .get("/openapi.json")
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(spec["paths"]["/v1/"]["get"]["operationId"], "legacy_list");
        if second {
            let v2 = client
                .raw("GET", "/v2/", &[("origin", FRONT)], &[])
                .await?
                .expect_status(200);
            assert_eq!(v2.header("x-app-route"), Some("catalog.v2.items_list"));
            assert_eq!(v2.header("access-control-allow-origin"), None);
        } else {
            let reply = client
                .raw("GET", "/v1/", &[("origin", OTHER)], &[])
                .await?
                .expect_status(200);
            assert_eq!(reply.header("access-control-allow-origin"), Some(OTHER));
        }
        app.close().await;
    }
    Ok(())
}

#[test]
fn grants_reject_ambiguous_aliases_duplicate_spellings_and_public_ids() -> Result<()> {
    const FRONT: &str = "https://store.example";
    let single = || {
        App::new("Catalog").mount(
            items("catalog.items")
                .api("/v1/")
                .operation_prefix("public"),
        )
    };
    let ambiguous = || {
        single()
            .cors(FRONT, &["items_list"], &[])
            .mount(items("archive.items").api("/v2/"))
    };
    let root = tempdir()?;
    for app in [
        ambiguous(),
        single().cors(FRONT, &["items_list", "catalog.items_list"], &[]),
        single().cors(FRONT, &["public_list"], &[]),
    ] {
        assert!(
            matches!(app.project(root.path()), Err(Error::Schema(message)) if message.contains("CORS"))
        );
    }
    assert!(
        ambiguous()
            .diagnostics(root.path())
            .iter()
            .any(|issue| issue.code() == "nuages.cors.operation")
    );
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn a_generated_staff_page_keeps_its_profile_alias_and_canonical_context() -> Result<()> {
    let catalog = items("catalog.items")
        .admin(Admin::at("/desk/"))
        .admin_page("stats", "Stats", |view| async move {
            Response::html(200, view.route_name().to_owned())
        });
    let (_root, app) = start(
        App::new("Catalog")
            .accounts(Accounts::username())
            .profile_route("admin_items_page_stats")
            .mount(catalog),
    )
    .await?;
    let staff = app.test_user("supervisor").await?;
    app.auth()?.set_staff(staff.id(), true).await?;
    let mut client = staff.login().await?;
    let page = client.get("/desk/pages/stats/").await?.expect_status(200);
    assert_eq!(page.text()?, "catalog.admin_items_page_stats");
    app.close().await;
    Ok(())
}

#[test]
fn explicit_routes_cannot_shadow_qualified_names_or_claim_legacy_links() -> Result<()> {
    let root = tempdir()?;
    for name in ["catalog.items_list", "items_list"] {
        let duplicate = Route::get(
            name,
            "/other/",
            || json!({"type":"string"}),
            |ctx: Context| async move { ctx.json("text") },
        )
        .public();
        let result = App::new("Catalog")
            .mount(items("catalog.items").api("/items/"))
            .route(duplicate)
            .project(root.path());
        assert!(
            matches!(result, Err(Error::Schema(msg)) if msg.contains("/other/") && msg.contains("/items/"))
        );
    }
    Ok(())
}

#[test]
fn reserved_and_duplicate_filter_keys_fail_before_creating_a_form_or_api() -> Result<()> {
    let root = tempdir()?;
    let list = || items("catalog.items").filter_by(Item::PAGE);
    for bad in [
        list().api("/api/"),
        list().pages("/items/"),
        list().admin(Admin::at("/admin/")),
        list().admin(Admin::at("/admin/").filter_by_as(Item::PAGE, "result")),
        list().api("/api/").filter_by_as(Item::PAGE, "lang"),
        list()
            .pages("/items/")
            .search(Item::TITLE)
            .filter_by_as(Item::PAGE, "q"),
        list().admin(
            Admin::at("/admin/")
                .filter_by_as(Item::TITLE, "published")
                .filter_by_as(Item::PAGE, "published"),
        ),
        list().admin(
            Admin::at("/admin/")
                .filter_by_as(Item::PAGE, "sort")
                .sortable(Item::TITLE),
        ),
    ] {
        let result = App::new("Catalog")
            .accounts(Accounts::username())
            .mount(bad)
            .project(root.path());
        assert!(
            matches!(result, Err(Error::Schema(msg)) if msg.contains("ambiguous query parameter"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn generated_list_links_share_the_declared_keys_and_validation() -> Result<()> {
    let links = Route::get(
        "links",
        "/links/",
        || json!({"type":"string"}),
        |ctx: Context| async move {
            let name = "catalog.items_list";
            for bad in [
                &[("page", "true")][..],
                &[("page", "0")],
                &[("page", "1"), ("page", "2")],
                &[("has_page", "1")],
                &[("lang", "unknown")],
                &[("q", "x"), ("q", "y")],
                &[("has_page:blank", "null")],
                &[("title", "test")],
                &[("caption", "test"), ("caption:blank", "empty")],
                &[("caption:blank", "null")],
                &[("sort", "-page")],
            ] {
                assert!(ctx.url_for_query(name, &[], bad).is_err(), "{bad:?}");
            }
            let args = [
                ("q", "한글 & +%"),
                ("page", "2"),
                ("has_page", "true"),
                ("lang", "en"),
            ];
            let link = ctx.url_for_query(name, &[], &args)?;
            assert_eq!(link, ctx.url_for_query("items_list", &[], &args)?);
            assert_eq!(
                ctx.url_for_query(name, &[], &[("caption:blank", "empty"), ("sort", "-title")])?,
                "/items/?caption%3Ablank=empty&sort=-title"
            );
            ctx.json(link)
        },
    )
    .public();
    let api = items("catalog.items")
        .api("/items/")
        .search(Item::TITLE)
        .filter_by_as(Item::TITLE, "caption")
        .sortable(Item::TITLE)
        .filter_by_as(Item::PAGE, "has_page");
    let (_root, app) = start(App::new("Catalog").mount(api).route(links)).await?;
    let mut guest = app.client();
    let path = guest.get("/links/").await?.expect_status(200).json()?;
    let path = path.as_str().unwrap();
    assert_eq!(
        path,
        "/items/?q=%ED%95%9C%EA%B8%80+%26+%2B%25&page=2&has_page=true&lang=en"
    );
    guest.get(path).await?.expect_status(200);
    guest
        .get("/items/?caption%3Ablank=empty&sort=-title")
        .await?
        .expect_status(200);
    guest.get("/items/?has_page=1").await?.expect_status(400);
    let spec = guest
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let params = spec["paths"]["/items/"]["get"]["parameters"]
        .as_array()
        .unwrap();
    for (key, kind) in [
        ("page", "integer"),
        ("has_page", "boolean"),
        ("caption", "string"),
        ("caption:blank", "string"),
        ("sort", "string"),
        ("q", "string"),
    ] {
        let field = params.iter().find(|p| p["name"] == key).unwrap();
        assert_eq!(field["schema"]["type"], kind);
    }
    app.close().await;
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn namespaced_html_and_admin_filters_round_trip_independent_query_keys() -> Result<()> {
    let links = Route::get(
        "links",
        "/links/",
        || json!({"type":"array"}),
        |ctx: Context| async move {
            let desk = "catalog.admin_items_list";
            let page = "catalog.page_items_list";
            assert!(ctx.url_for_query(desk, &[], &[("sort", "-page")]).is_err());
            assert!(
                ctx.url_for_query(desk, &[], &[("has_page", "true")])
                    .is_err()
            );
            assert!(ctx.url_for_query(page, &[], &[("sort", "title")]).is_err());
            ctx.json([
                ctx.url_for_query(page, &[], &[("has_page", "true")])?,
                ctx.url_for_query(desk, &[], &[("printed", "false"), ("sort", "-title")])?,
                ctx.url_for_query("library.page_items_list", &[], &[("page", "2")])?,
            ])
        },
    )
    .public();
    let catalog = items("catalog.items")
        .pages("/items/")
        .filter_by_as(Item::PAGE, "has_page")
        .admin(
            Admin::at("/desk/")
                .filter_by_as(Item::PAGE, "printed")
                .sortable(Item::TITLE),
        );
    let (_root, app) = start(
        App::new("Catalog")
            .accounts(Accounts::username())
            .mount(catalog)
            .mount(
                items("library.items")
                    .pages("/books/")
                    .admin(Admin::at("/office/")),
            )
            .route(links),
    )
    .await?;
    let mut client = app.client();
    let links = client.get("/links/").await?.expect_status(200).json()?;
    assert_eq!(
        links,
        json!([
            "/items/?has_page=true",
            "/desk/?printed=false&sort=-title",
            "/books/?page=2"
        ])
    );
    let response = client
        .get(links[0].as_str().unwrap())
        .await?
        .expect_status(200);
    let html = response.text()?;
    assert!(html.contains(r#"name="has_page""#) && html.contains(r#"value="true" selected"#));
    client
        .get(links[2].as_str().unwrap())
        .await?
        .expect_status(200);

    // An anonymous link never authorizes an admin request.
    let url = links[1].as_str().unwrap();
    client.get(url).await?.expect_status(401);
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = app.auth()?.create_user("librarian", &password).await?;
    app.auth()?.set_staff(actor.id, true).await?;
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"librarian","password":password}),
        )
        .await?
        .expect_status(200);
    let response = client.get(url).await?.expect_status(200);
    let html = response.text()?;
    assert!(html.contains(r#"name="printed""#) && html.contains(r#"value="false" selected"#));
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn named_keys_bind_by_name_and_share_constraints_with_links_and_openapi() -> Result<()> {
    #[derive(Model)]
    #[model(name = "festival.Pass", table = "festival_pass")]
    struct Pass {
        id: UuidKey<Self>,
    }

    #[derive(Model)]
    #[model(name = "festival.Room", table = "festival_room")]
    struct Room {
        id: Key<Self>,
    }

    #[derive(RouteParams)]
    struct Door {
        ticket: UuidKey<Pass>,
        room: Key<Room>,
    }

    const ENTRY: NamedRoute<Door> = NamedRoute::new("door", "/rooms/{room}/{ticket}/");

    for pattern in ["/rooms/{room}/", "/{other}/{room}/{ticket}/"] {
        let route = NamedRoute::<Door>::new("bad", pattern).get(
            || json!({"type":"string"}),
            |ctx, keys| async move { ctx.json(keys.room) },
        );
        let dir = tempdir()?;
        assert!(App::new("Desk").route(route).project(dir.path()).is_err());
    }
    let route = ENTRY
        .get(
            || json!({"type":"string"}),
            |ctx, keys| async move {
                assert!(ENTRY.url_with(&ctx, &keys, &[("page", "0")]).is_err());
                assert!(ctx.url_for_query("queue", &[], &[("room", "01")]).is_err());
                ctx.json(ENTRY.url_with(&ctx, &keys, &[("page", "2")])?)
            },
        )
        .public()
        .paged();
    let queue = Route::get(
        "queue",
        "/queue/",
        || json!({"type":"object"}),
        |ctx: Context| async move {
            ctx.json(json!({
                "rooms":ctx.query::<Vec<Key<Room>>>("room")?,
                "ticket":ctx.query::<UuidKey<Pass>>("ticket")?,
            }))
        },
    )
    .public()
    .query(QueryParam::key::<Room>("room").required().repeated())
    .query(QueryParam::key::<Pass>("ticket"));
    let (_dir, app) = start(App::new("Desk").route(route).route(queue)).await?;
    let mut visitor = app.client();
    let id = "ed05a5ef-746c-44d8-a02c-2b312a1a214b";
    let url = format!("/rooms/9007199254740997/{id}/");
    assert_eq!(
        visitor.get(&url).await?.expect_status(200).json()?,
        json!(format!("{url}?page=2"))
    );
    visitor
        .get(&format!("/rooms/9007199254740997/{}/", id.to_uppercase()))
        .await?
        .expect_status(404);
    visitor
        .get(&format!("/rooms/0/{id}/"))
        .await?
        .expect_status(404);
    let spec = visitor
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let params = spec["paths"]["/rooms/{room}/{ticket}/"]["get"]["parameters"]
        .as_array()
        .unwrap();
    let key = |name: &str| &params.iter().find(|p| p["name"] == name).unwrap()["schema"];
    assert_eq!(key("ticket")["format"], "uuid");
    assert_eq!(key("room")["pattern"], "^[1-9][0-9]*$");
    let queue = spec["paths"]["/queue/"]["get"]["parameters"]
        .as_array()
        .unwrap();
    let query = |name: &str| queue.iter().find(|p| p["name"] == name).unwrap();
    let rooms = query("room");
    assert_eq!(rooms["required"], true);
    assert_eq!(rooms["schema"]["items"], *key("room"));
    assert_eq!(query("ticket")["schema"], *key("ticket"));
    let schema = jsonschema::draft202012::new(&rooms["schema"]).unwrap();
    let ids = json!(["9223372036854775807", "2", "9223372036854775807"]);
    assert!(schema.is_valid(&ids));
    let result = visitor
        .get(&format!(
            "/queue/?room=9223372036854775807&room=2&room=9223372036854775807&ticket={id}"
        ))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(result, json!({"rooms":ids,"ticket":id}));
    assert!(!schema.is_valid(&json!([])));
    for value in ["0", "01", "-1", "", "9223372036854775808"] {
        assert!(!schema.is_valid(&json!(["1", value])));
        visitor
            .get(&format!("/queue/?room=1&room={value}"))
            .await?
            .expect_status(400);
    }
    visitor
        .get(&format!("/queue/?room=1&ticket={}", id.to_uppercase()))
        .await?
        .expect_status(400);
    visitor.get("/queue/").await?.expect_status(400);
    app.close().await;
    Ok(())
}
