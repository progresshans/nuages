//! Profile fields are ordinary application inputs only at account creation.
//! The public credentials, sessions and address-change API keep their shape.
use super::{CHANGE, CONFIRM, LOGIN, SIGNUP};
use nuages::{Client, prelude::*};
use serde_json::{Value, json};

const PAGE: &str = "/auth/signup/";
const VERIFY: &str = "/auth/email/confirm/";
const PROFILES: &str = "/profiles/";
const NOTE: &str = "private draft content";

#[derive(Model)]
#[model(name = "club.Profile", table = "club_profile", audit = Required)]
#[schema(fields(id, alias, private_note(write_only), version))]
struct Profile {
    id: Key<Self>,
    #[column(from_actor, unique, on_delete = Restrict)]
    owner: Ref<User>,
    #[column(unique, max_len = 16)]
    alias: String,
    private_note: String,
    version: Revision,
}

impl Policy for Profile {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        actor
            .and_then(Actor::key_for::<User>)
            .map_or_else(Filter::none, |key| Self::OWNER.belongs_to(key))
    }

    fn can_create(actor: &Actor) -> bool {
        actor.key_for::<User>().is_some()
    }
}

async fn start(root: &std::path::Path, accounts: Accounts) -> Result<Application> {
    let fields = Form::new()
        .field(Input::for_create(Profile::ALIAS).trim().non_blank())
        .field(Input::for_create(Profile::PRIVATE_NOTE));
    let project = App::new("Club")
        .accounts(accounts.signup().signup_profile::<Profile>("club.profiles", fields))
        .mount(Resource::<Profile>::new().name("club.profiles").api(PROFILES).pages("/members/"))
        // An override sees the same safe values as the built-in controls.
        .template("form.html", r#"{% extends "nuages/form.html" %}{% block main %}{{ super() }}{{ values.password }}{{ values.private_note }}{% endblock %}"#)
        .project(root)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    project.start().await
}

fn input<'a>(doc: &'a Value, endpoint: &str) -> &'a Value {
    &doc["paths"][endpoint]["post"]["requestBody"]["content"]["application/json"]["schema"]
}

async fn profile(client: &mut Client) -> Result<Value> {
    let page = client.get(PROFILES).await?.expect_status(200).json()?;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let item = &page["items"][0];
    assert!(item.get("owner").is_none() && item.get("private_note").is_none());
    Ok(item.clone())
}

#[tokio::test]
async fn username_signup_binds_once_and_returns_only_the_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = start(root.path(), Accounts::username().password_confirmation()).await?;
    let mut guest = app.client();
    let spec = guest
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let signup = input(&spec, SIGNUP);
    assert_eq!(signup["properties"]["alias"]["else"]["maxLength"], 16);
    assert_eq!(signup["properties"]["private_note"]["writeOnly"], true);
    assert!(input(&spec, LOGIN)["properties"].get("alias").is_none());
    let schema = jsonschema::draft202012::new(signup).unwrap();
    let form = guest.get(PAGE).await?.expect_status(200);
    assert!(form.text()?.contains("name=\"alias\""));
    let pass = UuidKey::<()>::new_v4()?.to_string();
    let mut data = [
        ("username", "reader"),
        ("password", &pass),
        ("password_confirm", &pass),
        ("alias", "Too many characters"),
        ("private_note", NOTE),
    ];
    let invalid = guest.post_form(PAGE, &data).await?.expect_status(422);
    let html = invalid.text()?;
    assert!(html.contains("Too many characters") && html.contains("data-path=\"alias\""));
    assert!(!html.contains(&pass) && !html.contains(NOTE));
    assert!(matches!(
        app.auth()?.find_user("reader").await,
        Err(Error::NotFound)
    ));
    data[3].1 = "  Reader  ";
    let saved = guest.post_form(PAGE, &data).await?.expect_status(303);
    assert_eq!(saved.header("location"), Some("/auth/login/"));
    assert!(guest.get("/api/session/").await?.json()?["user"].is_null());

    let mut next =
        json!({"username":"writer","password":pass,"password_confirm":pass,"private_note":NOTE});
    assert!(!schema.is_valid(&next));
    let rejected = guest
        .post_json(SIGNUP, next.clone())
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(rejected["errors"][0]["path"], json!(["alias"]));
    next["alias"] = "Writer".into();
    assert!(schema.is_valid(&next));
    let response = guest.post_json(SIGNUP, next).await?.expect_status(201);
    let writer = response.json()?;
    assert_eq!(writer["username"], "writer");
    assert!(writer.get("alias").is_none() && writer.get("private_note").is_none());
    let logged = guest
        .post_json(LOGIN, json!({"username":"reader","password":pass}))
        .await?
        .expect_status(200)
        .json()?;
    assert!(logged["user"].get("alias").is_none());
    let row = profile(&mut guest).await?;
    assert_eq!(row["alias"], "Reader");
    let id = row["id"].as_str().unwrap().parse().unwrap();
    let audit = app.audit("club.profiles", id).await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].actor_id, logged["user"]["id"].as_str().unwrap());
    assert_eq!(
        saved.header("x-request-id"),
        Some(audit[0].request_id.as_str())
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn email_profile_conflicts_preserve_the_proof_and_address_changes_cannot_rewrite_profiles()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let app = start(root.path(), Accounts::email().local_mailbox()).await?;
    let mut guest = app.client();
    let spec = guest
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    for endpoint in [SIGNUP, CHANGE, LOGIN] {
        assert!(input(&spec, endpoint)["properties"].get("alias").is_none());
    }
    let confirm = input(&spec, CONFIRM);
    let signup = jsonschema::draft202012::new(&confirm["anyOf"][0]).unwrap();
    let change = jsonschema::draft202012::new(&confirm["anyOf"][1]).unwrap();
    let first = guest.get(PAGE).await?.expect_status(200);
    assert!(!first.text()?.contains("name=\"alias\""));
    let pass = UuidKey::<()>::new_v4()?.to_string();
    let request = |name: &str| {
        json!({
            "username":name, "password":pass, "email":format!("{name}@example.test")
        })
    };
    let mut premature = request("reader");
    premature["alias"] = "Reader".into();
    guest.post_json(SIGNUP, premature).await?.expect_status(403);
    assert!(app.auth()?.take_mail().is_none());

    guest
        .post_json(SIGNUP, request("first"))
        .await?
        .expect_status(202);
    let first = app.auth()?.take_mail().unwrap();
    guest
        .post_form(
            VERIFY,
            &[
                ("token", &first.token),
                ("password", &pass),
                ("alias", "Taken"),
                ("private_note", NOTE),
            ],
        )
        .await?
        .expect_status(303);
    guest
        .post_json(SIGNUP, request("reader"))
        .await?
        .expect_status(202);
    let issued = app.auth()?.take_mail().unwrap();
    let link = format!("{VERIFY}?token={}", issued.token);
    let page = guest.get(&link).await?.expect_status(200);
    assert!(page.text()?.contains("name=\"alias\""));
    let mut payload = json!({"token":issued.token,"password":pass});
    assert!(change.is_valid(&payload) && !signup.is_valid(&payload));
    guest
        .post_json(CONFIRM, payload.clone())
        .await?
        .expect_status(422);

    // A duplicate in application data rolls back account creation and the
    // use of the verification link. A corrected retry can use that link.
    let collision = guest
        .post_form(
            VERIFY,
            &[
                ("token", &issued.token),
                ("password", &pass),
                ("alias", "Taken"),
                ("private_note", NOTE),
            ],
        )
        .await?
        .expect_status(409);
    let html = collision.text()?;
    assert!(html.contains("duplicate_profile") && html.contains("Taken"));
    assert_eq!(html.matches(&issued.token).count(), 1);
    assert!(!html.contains(&pass) && !html.contains(NOTE));
    assert!(matches!(
        app.auth()?.find_user("reader").await,
        Err(Error::NotFound)
    ));
    payload["alias"] = "Reader".into();
    payload["private_note"] = NOTE.into();
    assert!(signup.is_valid(&payload) && !change.is_valid(&payload));
    guest
        .post_json(CONFIRM, payload.clone())
        .await?
        .expect_status(204);
    guest.post_json(CONFIRM, payload).await?.expect_status(422);
    assert!(
        !guest
            .get(&link)
            .await?
            .expect_status(422)
            .text()?
            .contains(&issued.token)
    );

    let login = |email: &str| json!({"email":email,"password":pass});
    guest
        .post_json(LOGIN, login("reader@example.test"))
        .await?
        .expect_status(200);
    let initial = profile(&mut guest).await?;
    assert_eq!(initial["alias"], "Reader");
    guest
        .post_json(CHANGE, login("next@example.test"))
        .await?
        .expect_status(202);
    let change_mail = app.auth()?.take_mail().unwrap();
    let link = format!("{VERIFY}?token={}", change_mail.token);
    let change_form = guest.get(&link).await?.expect_status(200);
    assert!(!change_form.text()?.contains("name=\"alias\""));
    guest
        .post_json(
            CONFIRM,
            json!({"token":change_mail.token,"password":pass,"alias":"Replacement"}),
        )
        .await?
        .expect_status(400);
    guest
        .post_json(CONFIRM, json!({"token":change_mail.token,"password":pass}))
        .await?
        .expect_status(204);
    guest
        .post_json(LOGIN, login("next@example.test"))
        .await?
        .expect_status(200);
    assert_eq!(profile(&mut guest).await?, initial);
    app.close().await;
    Ok(())
}
