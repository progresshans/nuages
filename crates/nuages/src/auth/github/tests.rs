mod access;
#[cfg(feature = "html")]
mod address;
mod enrollment;
#[path = "../../../../../examples/testing/isolated.rs"]
mod isolated;
#[cfg(feature = "html")]
mod mail_pages;
mod mock;
#[cfg(feature = "html")]
mod pages;
#[cfg(feature = "mfa")]
mod staff_connect;
#[cfg(feature = "mfa")]
mod uuid_transition;

use super::{Accounts, CALLBACK, Error, Result, token};
use crate::{App, Application, Client, Context, Response, Route};
use mock::Mock;
use serde_json::{Value, json};
use std::path::Path;

const ORIGIN: &str = "https://festival.example.test";
const START: &str = "/api/auth/github/start/";
const PENDING: &str = "/api/auth/github/pending/";
const CONFIRM: &str = "/api/auth/github/confirm/";
const UNLINK: &str = "/api/auth/github/unlink/";
const SESSION: &str = "/api/session/";

async fn start(root: &Path, accounts: Accounts, html: bool) -> Result<Application> {
    start_on(root, accounts, html, None).await
}

async fn start_on(
    root: &Path,
    accounts: Accounts,
    html: bool,
    database: Option<&str>,
) -> Result<Application> {
    let definition = App::new("Festival")
        .origin(ORIGIN)
        .accounts(accounts)
        .route(
            Route::page("shows", "/shows/", |_: Context| async {
                Response::html(200, "Shows".into())
            })
            .public(),
        );
    let definition = if html {
        definition
    } else {
        definition.api_only()
    };
    let definition = if let Some(url) = database {
        definition.database_url(url)
    } else {
        definition
    };
    let project = definition.project(root)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    project.start().await
}

async fn local(app: &Application, name: &str, password: &str) -> Result<Client> {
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

async fn authorize(server: &Mock, client: &mut Client, action: &str) -> Result<String> {
    let result = client
        .post_json(START, json!({"action":action}))
        .await?
        .expect_status(200);
    let url = result.json()?;
    server
        .approve(url["authorization_url"].as_str().unwrap())
        .await
}

async fn callback(client: &mut Client, path: &str, destination: &str) -> Result<()> {
    let response = client.get(path).await?.expect_status(303);
    assert!(response.header("location") == Some(destination));
    assert!(response.header("set-cookie").is_none());
    assert!(response.bytes().is_empty());
    Ok(())
}

async fn proof(server: &Mock, client: &mut Client, action: &str) -> Result<Value> {
    let path = authorize(server, client, action).await?;
    callback(client, &path, PENDING).await?;
    let count = server.exchanges();
    callback(client, &path, &format!("{PENDING}?denied=1")).await?;
    assert_eq!(server.exchanges(), count);
    let pending = client.get(PENDING).await?.expect_status(200).json()?;
    assert_eq!(pending["action"], action);
    assert_eq!(pending["login"], "Octo");
    assert_eq!(pending.as_object().unwrap().len(), 3);
    Ok(json!({"action":action, "ticket":pending["ticket"]}))
}

#[tokio::test]
async fn verified_subject_needs_explicit_reauth_and_never_matches_by_handle_or_email() -> Result<()>
{
    login_flow(None).await
}

#[tokio::test]
#[ignore = "use ./db test with a dedicated temporary database"]
async fn isolated_github() -> Result<()> {
    login_flow(Some(&isolated::database_url()?)).await
}

async fn login_flow(database: Option<&str>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let password = token()?;
    let previous = start_on(root.path(), Accounts::username(), false, database).await?;
    previous.client().get(CALLBACK).await?.expect_status(404);
    let owner = previous.auth()?.create_user("Octo", &password).await?;
    previous
        .auth()?
        .set_verified_email(owner.id, "owner@example.test")
        .await?;
    previous.close().await;

    let app = start_on(root.path(), server.accounts(), false, database).await?;
    let mut guest = app.client();
    guest.get("/auth/github/").await?.expect_status(404);
    let spec = guest.get("/openapi.json").await?.json()?;
    let paths = &spec["paths"];
    assert!(paths[CALLBACK]["get"]["responses"]["303"].is_object());
    assert_eq!(paths[PENDING]["get"]["security"], json!([{"session":[]}]));
    assert!(paths[CONFIRM]["post"]["responses"]["204"].is_object());
    assert_eq!(
        paths[UNLINK]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"]
            ["password"]["writeOnly"],
        true
    );
    guest
        .post_json(START, json!({"action":"link"}))
        .await?
        .expect_status(401);
    guest
        .raw("POST", START, &[("origin", ORIGIN)], b"{}")
        .await?
        .expect_status(403);
    let unlinked = authorize(&server, &mut guest, "login").await?;
    let denied = format!("{PENDING}?denied=1");
    callback(&mut guest, &unlinked, &denied).await?;
    guest.get(&denied).await?.expect_status(422);
    assert!(guest.get(SESSION).await?.json()?["user"].is_null());

    let mut owner_browser = local(&app, "Octo", &password).await?;
    let mut other_device = local(&app, "Octo", &password).await?;
    let mut link = proof(&server, &mut owner_browser, "link").await?;
    link["password"] = "incorrect".into();
    owner_browser
        .post_json(CONFIRM, link.clone())
        .await?
        .expect_status(422);
    link["password"] = password.clone().into();
    other_device
        .post_json(CONFIRM, link.clone())
        .await?
        .expect_status(422);
    owner_browser
        .post_json(CONFIRM, link)
        .await?
        .expect_status(204);
    assert!(other_device.get(SESSION).await?.json()?["user"].is_null());

    app.auth()?.create_user("Other", &password).await?;
    let mut other = local(&app, "Other", &password).await?;
    let mut claim = proof(&server, &mut other, "link").await?;
    claim["password"] = password.clone().into();
    other.post_json(CONFIRM, claim).await?.expect_status(422);
    server.subject(777);
    let wrong = authorize(&server, &mut guest, "login").await?;
    callback(&mut guest, &wrong, &denied).await?;
    server.subject(319);
    let before = guest.csrf().await?;
    let login = proof(&server, &mut guest, "login").await?;
    assert!(guest.get(SESSION).await?.json()?["user"].is_null());
    let current = guest
        .post_json(CONFIRM, login.clone())
        .await?
        .expect_status(200)
        .json()?;
    assert!(current["csrf"] != before);
    assert_eq!(current["user"], json!(owner));
    guest.post_json(CONFIRM, login).await?.expect_status(422);
    let mut pending = app.client();
    let stale = proof(&server, &mut pending, "login").await?;
    app.auth()?.set_active(owner.id, false).await?;
    app.auth()?.set_active(owner.id, true).await?;
    pending.post_json(CONFIRM, stale).await?.expect_status(422);
    let stale = proof(&server, &mut pending, "login").await?;
    let mut owner_browser = local(&app, "Octo", &password).await?;
    owner_browser
        .post_json(UNLINK, json!({"password":"incorrect"}))
        .await?
        .expect_status(422);
    owner_browser
        .post_json(UNLINK, json!({"password":password}))
        .await?
        .expect_status(204);
    pending.post_json(CONFIRM, stale).await?.expect_status(422);
    let disconnected = authorize(&server, &mut pending, "login").await?;
    callback(&mut pending, &disconnected, &denied).await?;
    let audit = crate::db::query_scalar::<String>(
        "SELECT action FROM nuages_account_audit WHERE action LIKE 'github.%' ORDER BY id",
    )
    .fetch_all(&app.auth()?.pool)
    .await?;
    assert_eq!(audit, ["github.linked", "github.login", "github.unlinked"]);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn expired_denied_replaced_and_replayed_callbacks_cannot_exchange_a_code() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    for path in [
        "//outside.example/",
        "/bad\\url",
        "/../secret",
        CALLBACK,
        "/ok?return=evil",
    ] {
        assert!(
            server
                .accounts()
                .github_return_path(path)
                .validate()
                .is_err()
        );
    }
    let config = server.accounts().github_return_path("/client/continue/");
    let app = start(root.path(), config, false).await?;
    let mut client = app.client();
    let mut stranger = app.client();
    stranger.csrf().await?;
    let denied = "/client/continue/?denied=1";
    let first = authorize(&server, &mut client, "login").await?;
    let second = authorize(&server, &mut client, "login").await?;
    callback(&mut client, &first, denied).await?;
    callback(&mut stranger, &second, denied).await?;
    client
        .raw("HEAD", &second, &[], &[])
        .await?
        .expect_status(405);
    let (prefix, _) = second.split_once("&code=").unwrap();
    callback(
        &mut client,
        &format!("{prefix}&error=access_denied&error_description=private"),
        denied,
    )
    .await?;
    callback(&mut client, &second, denied).await?;
    let expired = authorize(&server, &mut client, "login").await?;
    sqlx::query("UPDATE nuages_github_flow SET expires_at = 0")
        .execute(app.auth()?.pool.sqlite())
        .await?;
    callback(&mut client, &expired, denied).await?;
    assert_eq!(server.exchanges(), 0);

    // A real code issued for a different S256 challenge is rejected by the
    // provider. The claimed callback is spent even when exchange fails.
    let current = authorize(&server, &mut client, "login").await?;
    let (state, _) = current.split_once("&code=").unwrap();
    let (_, mismatched_code) = second.split_once("&code=").unwrap();
    callback(
        &mut client,
        &format!("{state}&code={mismatched_code}"),
        denied,
    )
    .await?;
    callback(&mut client, &current, denied).await?;
    assert_eq!(server.exchanges(), 1);
    client.get(PENDING).await?.expect_status(422);
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn rendered_link_and_login_keep_browser_proofs_off_redirects() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let app = start(root.path(), server.accounts(), true).await?;
    let password = token()?;
    app.auth()?.create_user("Ada", &password).await?;
    let mut browser = local(&app, "Ada", &password).await?;
    let confirm = "/auth/github/confirm/";
    for action in ["link", "login"] {
        let page = if action == "link" {
            "/auth/github/"
        } else {
            "/auth/login/"
        };
        let form = browser.get(page).await?.expect_status(200);
        assert!(
            form.text()?
                .contains(&format!("name=\"action\" value=\"{action}\""))
        );
        let start = browser
            .post_form("/auth/github/start/", &[("action", action)])
            .await?
            .expect_status(200);
        let url = start
            .text()?
            .split_once("rel=\"noreferrer\" href=\"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap()
            .replace("&#x2f;", "/")
            .replace("&amp;", "&");
        let path = server.approve(&url).await?;
        callback(&mut browser, &path, confirm).await?;
        let page = browser.get(confirm).await?.expect_status(200);
        let html = page.text()?;
        assert!(html.contains("@Octo") && !html.contains("owner@example.test"));
        assert_eq!(
            html.contains("autocomplete=\"current-password\""),
            action == "link"
        );
        let ticket = html
            .split_once("name=\"ticket\" value=\"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        let mut data = vec![("ticket", ticket), ("action", action)];
        if action == "link" {
            data.push(("password", &password));
        }
        let result = browser.post_form(confirm, &data).await?.expect_status(303);
        assert!(!result.header("location").unwrap().contains('?'));
    }
    assert_eq!(
        browser.get(SESSION).await?.json()?["user"]["username"],
        "Ada"
    );
    let page = browser.get("/auth/github/").await?.expect_status(200);
    assert!(page.text()?.contains("unlink"));
    browser
        .post_form("/auth/github/unlink/", &[("password", &password)])
        .await?
        .expect_status(303);
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());
    Ok(())
}

#[cfg(feature = "mfa")]
#[tokio::test]
async fn enabling_staff_mfa_closes_even_a_previously_linked_login_method() -> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let password = token()?;
    let app = start(root.path(), server.accounts(), false).await?;
    let user = app.auth()?.create_user("Administrator", &password).await?;
    let mut browser = local(&app, "Administrator", &password).await?;
    let mut link = proof(&server, &mut browser, "link").await?;
    link["password"] = password.into();
    browser.post_json(CONFIRM, link).await?.expect_status(204);
    app.auth()?.set_staff(user.id, true).await?;
    app.close().await;

    let config = server
        .accounts()
        .staff_mfa("Example", super::super::random_bytes::<32>()?, 900);
    let app = start(root.path(), config, false).await?;
    let mut guest = app.client();
    let login = proof(&server, &mut guest, "login").await?;
    let error = guest
        .post_json(CONFIRM, login)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(error["errors"][0]["code"], "github_local_mfa");
    assert!(guest.get(SESSION).await?.json()?["user"].is_null());
    Ok(())
}

#[tokio::test]
async fn provider_io_failure_is_sanitized_and_never_retries_the_callback() -> Result<()> {
    let server = Mock::new().await?;
    let root = tempfile::tempdir()?;
    let app = start(root.path(), server.accounts(), false).await?;
    let mut browser = app.client();
    server.fail_profile();
    let path = authorize(&server, &mut browser, "login").await?;
    let failure = browser.get(&path).await?.expect_status(503);
    assert!(!failure.text()?.contains("sensitive-upstream"));
    assert_eq!(failure.json()?["code"], "unavailable");
    callback(&mut browser, &path, &format!("{PENDING}?denied=1")).await?;
    assert_eq!(server.exchanges(), 1);
    let path = authorize(&server, &mut browser, "login").await?;
    server.shutdown().await;
    let failure = browser.get(&path).await?.expect_status(503);
    assert!(!failure.text()?.contains("127.0.0.1"));
    callback(&mut browser, &path, &format!("{PENDING}?denied=1")).await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn previously_linked_github_accounts_keep_their_identity_and_reject_a_wrong_issuer()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let app = start(root.path(), server.accounts(), false).await?;
    let auth = app.auth()?;
    let user = auth.create_user("Existing", &token()?).await?;
    // A previously installed github_login used only this tuple and the
    // numeric GitHub subject. No new profile lookup should be needed to link.
    let old_site = crate::auth::digest(
        "github-site",
        &serde_json::to_string(&(ORIGIN, "test-app", "nuages_user", false))?,
    );
    crate::db::query(
        "INSERT INTO nuages_github_identity (site_key,subject_id,user_id) VALUES (?,?,?)",
    )
    .bind(old_site.as_slice())
    .bind(319_i64)
    .bind(user.id)
    .execute(&auth.pool)
    .await?;
    let mut client = app.client();
    let path = authorize(&server, &mut client, "login").await?;
    let denied = format!("{PENDING}?denied=1");
    callback(
        &mut client,
        &format!("{path}&iss=https%3A%2F%2Fother.example"),
        &denied,
    )
    .await?;
    callback(&mut client, &path, &denied).await?;
    assert_eq!(server.exchanges(), 0);
    let path = authorize(&server, &mut client, "login").await?;
    callback(
        &mut client,
        &format!("{path}&iss=https%3A%2F%2Fgithub.com%2Flogin%2Foauth"),
        PENDING,
    )
    .await?;
    let pending = client.get(PENDING).await?.expect_status(200).json()?;
    let login = client
        .post_json(
            CONFIRM,
            json!({"action":"login","ticket":pending["ticket"]}),
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(login["user"], json!(user));
    app.close().await;
    Ok(())
}
