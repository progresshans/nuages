//! Public HTTP contract with an isolated authorization-code provider. No
//! credentials, outbound requests or saved signing keys are needed.
mod enrollment;
#[path = "../../../../../examples/testing/isolated.rs"]
mod isolated;
mod management;
#[cfg(feature = "microsoft")]
mod microsoft;
mod mock;
mod returning;

use super::Kind;
use crate::{
    App, Application, Client, Context, Response, Result, Route,
    auth::{Accounts, token},
};
use mock::{Mock, Reply};
use serde_json::{Value, json};
use std::path::Path;

const ORIGIN: &str = "https://tickets.example.test";
const SESSION: &str = "/api/session/";
const DISPLAY: &str = "owner@example.test";
const CLIENT: &str = "00000000-0000-4000-8000-000000000001";
const GOOGLE_ISSUER: &str = "https://accounts.google.com";
const MICROSOFT_ISSUER: &str =
    "https://login.microsoftonline.com/00000000-0000-4000-8000-000000000002/v2.0";

#[derive(Clone, Copy)]
struct Provider {
    slug: &'static str,
    authorization: &'static str,
    issuer: &'static str,
    tenant: Option<&'static str>,
    key_issuer: Option<&'static str>,
    configure: fn(Accounts, String, String) -> Accounts,
}

#[cfg(feature = "google")]
const GOOGLE: Provider = Provider {
    slug: "google",
    authorization: "https://accounts.google.com/o/oauth2/v2/auth",
    issuer: GOOGLE_ISSUER,
    tenant: None,
    key_issuer: None,
    configure: |accounts, secret, base| {
        accounts
            .google(CLIENT, secret)
            .social_test_origin(Kind::Google, base)
    },
};

const PROVIDERS: &[Provider] = &[
    #[cfg(feature = "google")]
    GOOGLE,
    #[cfg(feature = "microsoft")]
    microsoft::MICROSOFT,
];

async fn start(
    dir: &Path,
    accounts: Accounts,
    database: Option<&str>,
    html: bool,
) -> Result<Application> {
    let app = App::new("Tickets").origin(ORIGIN).accounts(accounts);
    let app = if let Some(url) = database {
        app.database_url(url)
    } else {
        app
    };
    let app = if html {
        app.route(
            Route::page("shows", "/shows/", |_: Context| async {
                Response::html(200, "Shows".into())
            })
            .public(),
        )
    } else {
        app.api_only()
    };
    let project = app.project(dir)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    project.start().await
}

async fn local(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":name,"password":password}),
    )
    .await?
    .expect_status(200);
    Ok(c)
}

async fn callback(client: &mut Client, path: &str, target: &str) -> Result<()> {
    let res = client.get(path).await?.expect_status(303);
    assert!(res.header("location") == Some(target));
    assert!(res.header("set-cookie").is_none() && res.bytes().is_empty());
    Ok(())
}

impl Mock {
    fn api(&self, op: &str) -> String {
        format!("/api/auth/{}/{op}/", self.provider.slug)
    }

    async fn begin(&self, c: &mut Client, action: &str, reply: Reply) -> Result<String> {
        let data = c
            .post_json(&self.api("start"), json!({"action":action}))
            .await?
            .expect_status(200)
            .json()?;
        self.approve(data["authorization_url"].as_str().unwrap(), reply)
    }

    async fn denied(&self, c: &mut Client, path: &str) -> Result<()> {
        let pending = self.api("pending");
        callback(c, path, &format!("{pending}?denied=1")).await?;
        let res = c.get(&pending).await?.expect_status(422).json()?;
        assert_eq!(
            res["errors"][0]["code"],
            format!("{}_denied", self.provider.slug)
        );
        Ok(())
    }

    async fn proof(&self, c: &mut Client, action: &str) -> Result<Value> {
        self.proof_for(c, action, Reply::Valid).await
    }

    async fn proof_for(&self, c: &mut Client, action: &str, reply: Reply) -> Result<Value> {
        let path = self.begin(c, action, reply).await?;
        let pending = self.api("pending");
        callback(c, &path, &pending).await?;
        let count = self.exchanges();
        callback(c, &path, &format!("{pending}?denied=1")).await?;
        assert_eq!(self.exchanges(), count);
        let proof = c.get(&pending).await?.expect_status(200).json()?;
        assert_eq!(proof["action"], action);
        assert_eq!(proof["login"], DISPLAY);
        assert_eq!(proof.as_object().unwrap().len(), 3);
        Ok(json!({"action":action,"ticket":proof["ticket"]}))
    }

    async fn link(&self, app: &Application, name: &str, password: &str) -> Result<()> {
        let mut browser = local(app, name, password).await?;
        let mut proof = self.proof(&mut browser, "link").await?;
        let confirm = self.api("confirm");
        proof["password"] = "wrong".into();
        browser
            .post_json(&confirm, proof.clone())
            .await?
            .expect_status(422);
        proof["password"] = password.into();
        browser.post_json(&confirm, proof).await?.expect_status(204);
        assert!(browser.get(SESSION).await?.json()?["user"].is_null());
        Ok(())
    }

    async fn login(&self, c: &mut Client) -> Result<Value> {
        let before = c.csrf().await?;
        let proof = self.proof(c, "login").await?;
        assert!(c.get(SESSION).await?.json()?["user"].is_null());
        let confirm = self.api("confirm");
        let data = c
            .post_json(&confirm, proof.clone())
            .await?
            .expect_status(200)
            .json()?;
        assert!(data["csrf"] != before);
        c.post_json(&confirm, proof).await?.expect_status(422);
        Ok(data["user"].clone())
    }
}

#[tokio::test]
async fn link_login_and_disconnect_existing_accounts() -> Result<()> {
    lifecycle(None).await
}

#[tokio::test]
#[ignore = "use ./db test with a fresh database"]
async fn isolated_oidc() -> Result<()> {
    lifecycle(Some(&isolated::database_url()?)).await
}

async fn lifecycle(database: Option<&str>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Accounts::username();
    #[cfg(feature = "github")]
    let base = base.github("existing-fixture", token()?);
    let old = start(dir.path(), base.clone(), database, false).await?;
    let password = token()?;
    let owner = old.auth()?.create_user("Owner", &password).await?;
    old.auth()?.set_verified_email(owner.id, DISPLAY).await?;
    old.close().await;

    let mut accounts = base;
    let mut servers = Vec::new();
    for &provider in PROVIDERS {
        let server = Mock::new(provider).await?;
        accounts = server.enable(accounts);
        servers.push(server);
    }
    let app = start(dir.path(), accounts.clone(), database, false).await?;
    let spec = app.client().get("/openapi.json").await?.json()?;
    let paths = &spec["paths"];
    #[cfg(feature = "github")]
    assert!(paths["/api/auth/github/start/"]["post"].is_object());
    for server in &servers {
        assert!(paths[server.api("confirm")]["post"]["responses"]["204"].is_object());
        let mut guest = app.client();
        guest
            .post_json(&server.api("start"), json!({"action":"link"}))
            .await?
            .expect_status(401);
        // A verified email already belongs to Owner. The provider still
        // cannot log in until Owner explicitly binds this exact subject.
        let unmatched = server.begin(&mut guest, "login", Reply::Valid).await?;
        server.denied(&mut guest, &unmatched).await?;
        assert!(guest.get(SESSION).await?.json()?["user"].is_null());
        server.link(&app, "Owner", &password).await?;
    }
    app.close().await;

    let app = start(dir.path(), accounts, database, false).await?;
    for server in &servers {
        let mut guest = app.client();
        let wrong = server
            .begin(
                &mut guest,
                "login",
                Reply::Claims(json!({"sub":"different"})),
            )
            .await?;
        server.denied(&mut guest, &wrong).await?;
        assert_eq!(server.login(&mut guest).await?, json!(owner));
        let mut waiting = app.client();
        let stale = server.proof(&mut waiting, "login").await?;
        let unlink = server.api("unlink");
        guest
            .post_json(&unlink, json!({"password":"incorrect"}))
            .await?
            .expect_status(422);
        guest
            .post_json(&unlink, json!({"password":password}))
            .await?
            .expect_status(204);
        waiting
            .post_json(&server.api("confirm"), stale)
            .await?
            .expect_status(422);
        let disconnected = server.begin(&mut waiting, "login", Reply::Valid).await?;
        server.denied(&mut waiting, &disconnected).await?;
    }
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn cached_keys_rotate_once_and_an_access_token_alone_cannot_sign_in() -> Result<()> {
    for &provider in PROVIDERS {
        let dir = tempfile::tempdir()?;
        let mut server = Mock::new(provider).await?;
        let app = start(dir.path(), server.enable(Accounts::username()), None, false).await?;
        let password = token()?;
        let owner = app.auth()?.create_user("Owner", &password).await?;
        server.link(&app, "Owner", &password).await?;
        assert_eq!(server.key_requests(), 1);
        for _ in 0..2 {
            assert_eq!(server.login(&mut app.client()).await?, json!(owner));
            assert_eq!(server.key_requests(), 1);
        }

        // The initial set is still cacheable. A different kid prompts a
        // single refresh, and later logins reuse that replacement key.
        server.rotate()?;
        for _ in 0..2 {
            assert_eq!(server.login(&mut app.client()).await?, json!(owner));
            assert_eq!(server.key_requests(), 2);
        }

        let mut guest = app.client();
        let before = server.exchanges();
        let path = server
            .begin(&mut guest, "login", Reply::MissingIdToken)
            .await?;
        server.denied(&mut guest, &path).await?;
        assert!(guest.get(SESSION).await?.json()?["user"].is_null());
        assert_eq!(server.exchanges(), before + 1);
        assert_eq!(server.key_requests(), 2);
        app.close().await;
    }
    Ok(())
}

#[tokio::test]
async fn rejected_claims_never_offer_a_link_or_allow_callback_reuse() -> Result<()> {
    for &provider in PROVIDERS {
        let dir = tempfile::tempdir()?;
        let server = Mock::new(provider).await?;
        let app = start(
            dir.path(),
            server.enable(Accounts::username().attempt_limit(30, 300)),
            None,
            false,
        )
        .await?;
        let password = token()?;
        app.auth()?.create_user("Owner", &password).await?;
        let mut browser = local(&app, "Owner", &password).await?;
        for reply in [
            Reply::UnpublishedKey,
            Reply::OtherAccessToken,
            Reply::OtherCode,
            Reply::Claims(json!({"iss":"https://other.example.test"})),
            Reply::Claims(json!({"aud":"unrelated-client"})),
            Reply::Claims(json!({"azp":"unrelated-client"})),
            Reply::Claims(json!({"exp":1})),
            Reply::Claims(json!({"nonce":"unrelated-nonce"})),
            Reply::Claims(json!({"nonce":null})),
            Reply::Claims(json!({"sub":""})),
        ] {
            let path = server.begin(&mut browser, "link", reply).await?;
            let before = server.exchanges();
            server.denied(&mut browser, &path).await?;
            server.denied(&mut browser, &path).await?;
            assert_eq!(server.exchanges(), before + 1);
        }
        // An issuer from the other provider spends the browser state before
        // any exchange. Removing the parameter cannot resurrect that state.
        let other = if provider.issuer == GOOGLE_ISSUER {
            MICROSOFT_ISSUER
        } else {
            GOOGLE_ISSUER
        };
        let path = server.begin(&mut browser, "link", Reply::Valid).await?;
        let issuer = form_urlencoded::Serializer::new(String::new())
            .append_pair("iss", other)
            .finish();
        let before = server.exchanges();
        server
            .denied(&mut browser, &format!("{path}&{issuer}"))
            .await?;
        server.denied(&mut browser, &path).await?;
        assert_eq!(server.exchanges(), before);

        // Both standard and provider-extended returns must still work.
        server.proof(&mut browser, "link").await?;
        server
            .proof_for(&mut browser, "link", Reply::BrowserReturn)
            .await?;
        assert_eq!(server.exchanges(), before + 2);
        app.close().await;
    }
    Ok(())
}

#[cfg(feature = "mfa")]
#[tokio::test]
async fn previously_linked_sign_in_cannot_replace_staff_mfa() -> Result<()> {
    for &provider in PROVIDERS {
        let dir = tempfile::tempdir()?;
        let server = Mock::new(provider).await?;
        let accounts = server.enable(Accounts::username());
        let original = start(dir.path(), accounts.clone(), None, false).await?;
        let password = token()?;
        let owner = original.auth()?.create_user("Owner", &password).await?;
        server.link(&original, "Owner", &password).await?;
        original.auth()?.set_staff(owner.id, true).await?;
        original.close().await;

        let accounts = accounts.staff_mfa("Festival", crate::auth::random_bytes()?, 900);
        let app = start(dir.path(), accounts, None, false).await?;
        let mut guest = app.client();
        let proof = server.proof(&mut guest, "login").await?;
        let denied = guest
            .post_json(&server.api("confirm"), proof)
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(
            denied["errors"][0]["code"],
            format!("{}_local_mfa", provider.slug)
        );
        assert!(guest.get(SESSION).await?.json()?["user"].is_null());
        app.close().await;
    }
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn rendered_confirmation_shows_the_identity_before_linking() -> Result<()> {
    for &provider in PROVIDERS {
        let dir = tempfile::tempdir()?;
        let server = Mock::new(provider).await?;
        let app = start(dir.path(), server.enable(Accounts::username()), None, true).await?;
        let password = token()?;
        app.auth()?.create_user("Owner", &password).await?;
        let mut c = local(&app, "Owner", &password).await?;
        let home = format!("/auth/{}/", provider.slug);
        let confirm = format!("{home}confirm/");
        for action in ["link", "login"] {
            let form = if action == "link" {
                home.as_str()
            } else {
                "/auth/login/"
            };
            let page = c.get(form).await?.expect_status(200);
            let start = format!("{home}start/");
            assert!(page.text()?.replace("&#x2f;", "/").contains(&start));
            let handoff = c
                .post_form(&start, &[("action", action)])
                .await?
                .expect_status(200);
            let html = handoff.text()?.replace("&#x2f;", "/").replace("&amp;", "&");
            let url = html
                .split('"')
                .find(|s| s.starts_with(provider.authorization))
                .unwrap();
            let path = server.approve(url, Reply::Valid)?;
            callback(&mut c, &path, &confirm).await?;
            let page = c.get(&confirm).await?.expect_status(200);
            let html = page.text()?;
            assert!(html.contains(DISPLAY));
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
            c.post_form(&confirm, &data).await?.expect_status(303);
        }
        assert_eq!(c.get(SESSION).await?.json()?["user"]["username"], "Owner");
        c.post_form(&format!("{home}unlink/"), &[("password", &password)])
            .await?
            .expect_status(303);
        assert!(c.get(SESSION).await?.json()?["user"].is_null());
        app.close().await;
    }
    Ok(())
}
