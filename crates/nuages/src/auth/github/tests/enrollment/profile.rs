//! One account, provider identity, recovery method and application record.
use super::{CONFIRM, Mock, ORIGIN, SESSION, begin, proof};
use crate::{Client, prelude::*};
use serde_json::{Value, json};
use std::path::Path;

const BADGES: &str = "/api/badges/";
const RESOURCE: &str = "festival.badges";

#[derive(Model)]
#[model(name = "festival.Badge", table = "festival_badge", audit = Required)]
#[schema(fields(id, label, version))]
struct Badge {
    id: Key<Self>,
    #[column(from_actor, unique, on_delete = Restrict)]
    owner: Ref<User>,
    #[column(unique, max_len = 32)]
    label: String,
    version: Revision,
}

impl Policy for Badge {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        actor
            .and_then(Actor::key_for::<User>)
            .map_or_else(Filter::none, |key| Self::OWNER.belongs_to(key))
    }

    fn can_create(actor: &Actor) -> bool {
        actor.key_for::<User>().is_some()
    }
}

async fn fixture(root: &Path, server: &Mock, html: bool) -> Result<Application> {
    let admission = Form::new()
        .field(Input::text("invite").required().secret())
        .validate_with(|row| {
            if row.text("invite")? == "entry-pass" {
                Ok(())
            } else {
                Err(Error::field("invite", "invalid_input"))
            }
        });
    let badge = Form::new().field(Input::for_create(Badge::LABEL).trim().non_blank());
    let accounts = server.enable(
        Accounts::username()
            .signup()
            .password_confirmation()
            .social_signup_form(admission)
            .signup_profile::<Badge>(RESOURCE, badge),
    );
    let app = App::new("Festival")
        .origin(ORIGIN)
        .accounts(accounts)
        .mount(
            Resource::<Badge>::new()
                .name(RESOURCE)
                .api(BADGES)
                .pages("/badges/"),
        );
    let project = if html { app } else { app.api_only() }.project(root)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    project.start().await
}

async fn saved(browser: &mut Client) -> Result<Value> {
    let records = browser.get(BADGES).await?.expect_status(200).json()?;
    let rows = records["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["label"], "River");
    assert_eq!(rows[0]["version"], 1);
    assert!(rows[0].get("owner").is_none() && rows[0].get("invite").is_none());
    Ok(rows[0].clone())
}

#[tokio::test]
async fn profile_conflict_keeps_the_social_signup_retryable_and_login_never_recreates_it()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let app = fixture(root.path(), &server, false).await?;
    let password = super::token()?;
    let mut local = app.client();
    local.post_json("/api/auth/signup/", json!({
        "username":"existing","password":password,"password_confirm":password,"label":"Taken"
    })).await?.expect_status(201);
    let mut browser = app.client();
    let pending = begin(&server, &mut browser).await?;
    let mut request = json!({
        "action":"signup", "ticket":pending["ticket"], "username":"Guest",
        "invite":"entry-pass","label":"Taken"
    });
    browser
        .post_json(CONFIRM, request.clone())
        .await?
        .expect_status(409);
    assert!(matches!(
        app.auth()?.find_user("Guest").await,
        Err(Error::NotFound)
    ));
    assert!(browser.get(SESSION).await?.json()?["user"].is_null());
    request["label"] = json!("  River  ");
    let response = browser
        .post_json(CONFIRM, request)
        .await?
        .expect_status(201);
    let outcome = response.json()?;
    assert!(outcome["recovery_key"].is_string());
    assert!(outcome["user"].get("label").is_none());
    assert!(!response.text()?.contains("entry-pass"));
    let original = saved(&mut browser).await?;
    let mut returning = app.client();
    let login = proof(&server, &mut returning, "login").await?;
    returning
        .post_json(CONFIRM, login)
        .await?
        .expect_status(200);
    assert_eq!(saved(&mut returning).await?, original);
    let audit = app
        .audit(RESOURCE, original["id"].as_str().unwrap().parse().unwrap())
        .await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].action, "create");
    assert_eq!(
        response.header("x-request-id"),
        Some(audit[0].request_id.as_str())
    );
    let mut owner = super::local(&app, "existing", &password).await?;
    assert_eq!(
        owner.get(BADGES).await?.json()?["items"][0]["label"],
        "Taken"
    );
    app.close().await;
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn browser_redisplays_only_readable_signup_fields_and_uses_one_ticket() -> Result<()> {
    use super::super::pages;
    let root = tempfile::tempdir()?;
    let server = Mock::new().await?;
    let app = fixture(root.path(), &server, true).await?;
    let mut browser = app.client();
    let page = pages::begin(&server, &mut browser).await?;
    let ticket = pages::attribute(page.text()?, "name=\"ticket\" value=\"");
    let fields = |invite| {
        [
            ("action", "signup"),
            ("ticket", ticket),
            ("username", "Guest"),
            ("label", "River"),
            ("invite", invite),
        ]
    };
    let bad = pages::submit(&mut browser, &page, &fields("declined-secret"))
        .await?
        .expect_status(422);
    assert!(!bad.text()?.contains("declined-secret"));
    assert!(bad.text()?.contains("value=\"River\""));
    assert!(matches!(
        app.auth()?.find_user("Guest").await,
        Err(Error::NotFound)
    ));
    pages::submit(&mut browser, &bad, &fields("entry-pass"))
        .await?
        .expect_status(201);
    saved(&mut browser).await?;
    app.close().await;
    Ok(())
}
