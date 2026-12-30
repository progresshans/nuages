//! A private reservation API with partial edits, full replacements and
//! bodyless cancellation. These handlers use only the application's public API.
use nuages::{Client, TestResponse, prelude::*};
use serde::Deserialize;
use serde_json::{Value, json};

mod cors;
mod middleware;

const PATH: &str = "/v1/reservations/{id}/";
const ORIGIN: &str = "http://127.0.0.1:8000";

#[derive(Model)]
#[model(name = "booking.Reservation", table = "http_reservation")]
struct Reservation {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    owner: Ref<User>,
    title: String,
    note: Option<String>,
    version: Revision,
}

#[derive(Deserialize)]
struct Edit {
    #[serde(default)]
    title: Change<String>,
    #[serde(default)]
    note: Change<Option<String>>,
    version: Revision,
}

fn full() -> Value {
    json!({
        "type":"object", "additionalProperties":false,
        "properties":{
            "title":{"type":"string"}, "note":{"type":["string","null"]},
            "version":{"type":"integer","minimum":1}
        },
        "required":["title","note","version"]
    })
}

fn patch() -> Value {
    let mut schema = full();
    schema["required"] = json!(["version"]);
    schema["minProperties"] = 2.into();
    schema
}

fn owned(cmd: &Command) -> Result<QuerySet<Reservation>> {
    let user = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
    Ok(QuerySet::new(Reservation::OWNER.belongs_to(user)))
}

fn view(ctx: &Context, row: Reservation) -> Result<Response> {
    ctx.json(json!({"title":row.title, "note":row.note, "version":row.version}))
}

async fn find(ctx: &Context) -> Result<Reservation> {
    let mut cmd = ctx.command().await?;
    assert!(cmd.is_read_only());
    let query = owned(&cmd)?;
    let row = cmd.get(&query, ctx.path_key::<Reservation>("id")?).await?;
    cmd.rollback().await?;
    Ok(row)
}

async fn read(ctx: Context) -> Result<Response> {
    let row = find(&ctx).await?;
    view(&ctx, row)
}

async fn edit(mut ctx: Context) -> Result<Response> {
    let data: Edit = ctx.input()?;
    let mut changes = vec![];
    if let Change::Set(title) = data.title {
        changes.push(Reservation::TITLE.set(title));
    }
    if let Change::Set(note) = data.note {
        changes.push(Reservation::NOTE.set(note));
    }
    let mut cmd = ctx.command().await?;
    let query = owned(&cmd)?;
    let id = ctx.path_key::<Reservation>("id")?;
    let row = cmd.update(&query, id, Some(data.version), changes).await?;
    cmd.record(id, "edit", &[], row.version.get(), false)
        .await?;
    cmd.commit().await?;
    view(&ctx, row)
}

async fn cancel(ctx: Context) -> Result<()> {
    let version = ctx
        .query::<i64>("version")?
        .ok_or(Error::Invalid("version"))?;
    let id = ctx.path_key::<Reservation>("id")?;
    let mut cmd = ctx.command().await?;
    let query = owned(&cmd)?;
    cmd.lock(&query, id).await?;
    cmd.record(id, "cancel", &[], version, false).await?;
    cmd.delete(&query, id, Some(Revision::new(version)?))
        .await?;
    cmd.commit().await
}

fn app() -> App {
    let app = App::new("Reservations")
        .accounts(Accounts::username())
        .commands()
        .model::<Reservation>()
        .route(
            Route::get("booking.read", PATH, full, read)
                .version("v1")
                .deprecated("2026-01-01", "2027-01-01"),
        )
        .route(Route::patch("booking.edit", PATH, patch, full, edit).version("v1"))
        .route(Route::put_replace("booking.replace", PATH, full, full, edit).version("v1"))
        .route(
            Route::delete("booking.cancel", PATH, cancel)
                .query(QueryParam::integer("version").required())
                .version("v1"),
        )
        .route(
            Route::get(
                "booking.current",
                "/v2/reservations/{id}/",
                || json!({"type":"string"}),
                |ctx| async move {
                    let row = find(&ctx).await?;
                    ctx.json(row.title)
                },
            )
            .version("v2"),
        );
    #[cfg(feature = "html")]
    let app = app
        .route(Route::page(
            "booking.page",
            "/desk/{id}/",
            |ctx| async move {
                let id = ctx.path_key::<Reservation>("id")?;
                let url = ctx.url_for("booking.edit", &[("id", &id.to_string())])?;
                Response::html(200, format!(r#"<form data-api="{url}"></form>"#))
            },
        ))
        .route(Route::patch(
            "booking.desk_edit",
            "/desk/{id}/",
            patch,
            full,
            edit,
        ));
    app
}

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":name,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

fn problem(response: TestResponse, status: u16, code: &str) -> Result<Value> {
    let response = response.expect_status(status);
    assert_eq!(
        response.header("content-type"),
        Some("application/problem+json")
    );
    let body = response.json()?;
    assert_eq!(body["code"], code);
    assert_eq!(body["request_id"], response.header("x-request-id").unwrap());
    Ok(body)
}

fn contract(document: &Value) {
    let route = &document["paths"][PATH];
    let read = &route["get"];
    assert_eq!(read["deprecated"], true);
    assert_eq!(read["x-deprecated-since"], "2026-01-01");
    assert_eq!(read["x-sunset"], "2027-01-01");
    assert_eq!(
        read["responses"]["200"]["headers"]["Deprecation"]["schema"]["const"],
        "@1767225600"
    );
    for method in ["patch", "put", "delete"] {
        let operation = &route[method];
        assert_eq!(operation["x-api-version"], "v1");
        assert_eq!(operation["security"], json!([{"session":[]}]));
        for header in ["Origin", "X-CSRF-Token"] {
            assert!(
                operation["parameters"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["name"] == header && p["in"] == "header" && p["required"] == true)
            );
        }
    }
    for (method, input) in [("patch", patch()), ("put", full())] {
        let body = &route[method]["requestBody"];
        assert_eq!(body["required"], true);
        assert_eq!(body["content"]["application/json"]["schema"], input);
    }
    let delete = &route["delete"];
    assert!(delete.get("requestBody").is_none());
    assert!(delete["responses"]["204"].is_object());
    assert!(delete["responses"]["204"].get("content").is_none());
    assert!(delete["responses"].get("200").is_none());
    assert!(
        delete["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "version" && p["in"] == "query" && p["required"] == true)
    );
    assert!(route.get("post").is_none());
    let latest = &document["paths"]["/v2/reservations/{id}/"]["get"];
    assert_eq!(latest["x-api-version"], "v2");
    assert_eq!(
        latest["responses"]["200"]["content"]["application/json"]["schema"]["type"],
        "string"
    );
    assert!(latest.get("deprecated").is_none());
    #[cfg(feature = "html")]
    {
        let desk = &document["paths"]["/desk/{id}/"];
        assert!(desk.get("get").is_none());
        assert_eq!(desk["patch"]["operationId"], "booking.desk_edit");
    }
}

#[tokio::test]
async fn versioned_json_methods_share_the_session_and_preserve_omissions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = app().project(root.path())?;
    let spec = project.describe();
    contract(&spec);
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = app.auth()?.create_user("attendee", &password).await?;
    app.auth()?.create_user("visitor", &password).await?;
    let mut cmd = app.command(actor.key_for::<User>().unwrap()).await?;
    let id = cmd
        .insert(vec![
            Reservation::OWNER.set(Ref::new(actor.key_for::<User>().unwrap())),
            Reservation::TITLE.set("Workshop".into()),
            Reservation::NOTE.set(Some("Window".into())),
        ])
        .await?
        .id;
    cmd.commit().await?;

    let path = format!("/v1/reservations/{id}/");
    let mut guest = app.client();
    let options = guest
        .raw("OPTIONS", &path, &[], b"")
        .await?
        .expect_status(204);
    let unsupported = guest.raw("POST", &path, &[], b"").await?;
    let allow = options.header("allow").unwrap();
    assert_eq!(unsupported.header("allow"), Some(allow));
    for method in ["GET", "HEAD", "OPTIONS", "PATCH", "PUT", "DELETE"] {
        assert!(allow.split(',').any(|v| v.trim() == method));
    }
    assert!(!allow.contains("POST"));
    problem(unsupported, 405, "method_not_allowed")?;
    let locked = guest.get(&path).await?;
    assert_eq!(locked.header("api-version"), Some("v1"));
    let unauthorized = &spec["paths"][PATH]["get"]["responses"]["401"];
    assert_eq!(
        unauthorized["headers"]["WWW-Authenticate"]["required"],
        true
    );
    assert_eq!(
        unauthorized["content"]["application/problem+json"]["schema"]["$ref"],
        "#/components/schemas/Problem"
    );
    for header in ["API-Version", "Sunset", "Deprecation"] {
        assert_eq!(
            unauthorized["headers"][header]["schema"]["const"].as_str(),
            locked.header(header)
        );
    }
    problem(locked, 401, "login_required")?;
    guest
        .patch_json(&path, json!({"title":"Guest","version":1}))
        .await?
        .expect_status(401);
    let mut outsider = login(&app, "visitor", &password).await?;
    outsider
        .delete(&format!("{path}?version=1"))
        .await?
        .expect_status(404);
    outsider
        .put_json(&path, json!({"title":"Other","note":null,"version":1}))
        .await?
        .expect_status(404);

    let mut client = login(&app, "attendee", &password).await?;
    let head = client
        .raw("HEAD", &path, &[], b"")
        .await?
        .expect_status(200);
    assert!(head.bytes().is_empty());
    assert_eq!(head.header("deprecation"), Some("@1767225600"));
    assert_eq!(head.header("sunset"), Some("Fri, 01 Jan 2027 00:00:00 GMT"));
    let latest = client
        .get(&format!("/v2/reservations/{id}/"))
        .await?
        .expect_status(200);
    assert_eq!(latest.header("api-version"), Some("v2"));
    assert_eq!(latest.json()?, "Workshop");
    assert!(latest.header("deprecation").is_none());
    #[cfg(feature = "html")]
    assert!(
        client
            .get(&format!("/desk/{id}/"))
            .await?
            .expect_status(200)
            .text()?
            .contains(&path)
    );
    refused_writes(&mut client, &path).await?;
    assert!(app.audit(Reservation::NAME, id.get()).await?.is_empty());

    let renamed = client
        .patch_json(&path, json!({"title":"Stage","version":1}))
        .await?
        .expect_status(200);
    assert_eq!(
        renamed.json()?,
        json!({"title":"Stage","note":"Window","version":2})
    );
    let cleared = client
        .patch_json(&path, json!({"note":null,"version":2}))
        .await?
        .expect_status(200);
    assert_eq!(
        cleared.json()?,
        json!({"title":"Stage","note":null,"version":3})
    );
    let replaced = client
        .put_json(&path, json!({"title":"Concert","note":"Door","version":3}))
        .await?
        .expect_status(200);
    assert_eq!(
        replaced.json()?,
        json!({"title":"Concert","note":"Door","version":4})
    );
    let stale = client
        .delete(&format!("{path}?version=3"))
        .await?
        .expect_status(409);
    assert_eq!(spec["paths"][PATH]["delete"]["responses"]["409"]["headers"]["API-Version"]["schema"]["const"].as_str(),
        stale.header("api-version"));
    let deleted = client
        .delete(&format!("{path}?version=4"))
        .await?
        .expect_status(204);
    assert!(deleted.bytes().is_empty());
    assert_eq!(deleted.header("api-version"), Some("v1"));
    client.get(&path).await?.expect_status(404);
    let audit = app.audit(Reservation::NAME, id.get()).await?;
    let actions: Vec<_> = audit.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(actions, ["edit", "edit", "edit", "cancel"]);
    app.close().await;
    Ok(())
}

async fn refused_writes(client: &mut Client, path: &str) -> Result<()> {
    let csrf = client.csrf().await?;
    let headers = [("origin", ORIGIN), ("x-csrf-token", csrf.as_str())];
    let delete = format!("{path}?version=1");
    for method in ["PATCH", "PUT", "DELETE"] {
        let url = if method == "DELETE" { &delete } else { path };
        let missing = client.raw(method, url, &[("origin", ORIGIN)], b"{").await?;
        problem(missing, 403, "csrf_failed")?;
        let foreign = client
            .raw(
                method,
                url,
                &[("origin", "https://example.invalid"), headers[1]],
                b"{",
            )
            .await?;
        problem(foreign, 403, "csrf_failed")?;
    }
    for method in ["PUT", "PATCH"] {
        client
            .raw(method, path, &headers, b"{}")
            .await?
            .expect_status(415);
        client
            .raw(
                method,
                path,
                &[headers[0], headers[1], ("content-type", "text/plain")],
                b"{}",
            )
            .await?
            .expect_status(415);
        let json_headers = [
            headers[0],
            headers[1],
            ("content-type", "application/json; charset=utf-8"),
        ];
        client
            .raw(method, path, &json_headers, br#"{"title":"a","title":"b"}"#)
            .await?
            .expect_status(400);
    }
    let incomplete = client
        .put_json(path, json!({"title":"Incomplete","version":1}))
        .await?;
    assert_eq!(
        problem(incomplete, 422, "validation_failed")?["errors"][0]["path"],
        json!(["note"])
    );
    client
        .patch_json(path, json!({"owner":"2","title":"Forbidden","version":1}))
        .await?
        .expect_status(422);
    client
        .patch_json(path, json!({"title":null,"version":1}))
        .await?
        .expect_status(422);
    client
        .patch_json(path, json!({"version":1}))
        .await?
        .expect_status(422);
    client
        .raw("DELETE", &delete, &headers, b"{}")
        .await?
        .expect_status(400);
    client.delete(path).await?.expect_status(400);
    Ok(())
}

#[test]
fn reject_ambiguous_or_public_writes_at_registration() -> Result<()> {
    let root = tempfile::tempdir()?;
    let patch_route = || Route::patch("edit", PATH, patch, full, edit);
    let put = |schema: fn() -> Value| Route::put_replace("replace", PATH, schema, full, edit);
    let delete = || Route::delete("cancel", PATH, cancel);
    for invalid in [
        patch_route().public(),
        put(full).public(),
        delete().public(),
        patch_route().created(),
        delete().created(),
        delete().paged(),
        put(patch),
        put(|| json!({"type":"object"})),
        put(
            || json!({"type":"object","properties":{"title":{"type":"string"}},"required":["title"]}),
        ),
        patch_route().version("v1\r\nbad"),
        delete().version("v1").version("v2"),
        patch_route().deprecated("2026-02-30", "2026-03-01"),
        patch_route().deprecated("2027-01-01", "2027-01-01"),
        #[cfg(feature = "images")]
        patch_route().with_image(),
    ] {
        assert!(matches!(
            App::new("Bad route")
                .accounts(Accounts::username())
                .route(invalid)
                .project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    assert!(matches!(
        App::new("Missing accounts")
            .route(delete())
            .project(root.path()),
        Err(Error::Schema(_))
    ));
    Ok(())
}
