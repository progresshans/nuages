//! Configuration must fail before registration can persist an account.
use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name="members.Profile",table="joined_profile",audit=Required)]
#[schema(fields(id, nickname, years, version))]
struct Profile {
    id: Key<Self>,
    #[column(from_actor, unique, on_delete=Restrict)]
    owner: Ref<User>,
    nickname: String,
    years: Option<i64>,
    version: Revision,
}

impl Policy for Profile {
    fn can_create(actor: &Actor) -> bool {
        actor.key_for::<User>().is_some()
    }
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        actor
            .and_then(Actor::key_for::<User>)
            .map_or_else(Filter::none, |owner| Self::OWNER.belongs_to(owner))
    }
}

#[derive(Model)]
#[model(name = "members.Note", table = "joined_note")]
#[schema(fields(id, title))]
struct Note {
    id: Key<Self>,
    #[column(from_actor, on_delete=Restrict)]
    owner: Ref<User>,
    title: String,
}

impl Policy for Note {}

const PROFILES: &str = "members.profiles";

fn fields() -> Form {
    Form::new()
        .field(Input::text("badge").trim().required())
        .field(Input::for_create(Profile::YEARS).json_u32())
}

fn profiles() -> Resource<Profile> {
    Resource::new()
        .name(PROFILES)
        .api("/profiles/")
        .with_schema(Schema::new().field(Profile::NICKNAME, FieldOptions::new().alias("badge")))
}

fn accounts() -> Accounts {
    Accounts::username()
        .signup()
        .signup_profile::<Profile>(PROFILES, fields())
}

#[test]
fn validate_typed_owner_and_public_input_names_at_registration() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = |accounts| App::new("Club").accounts(accounts).api_only();
    let signup = |form| {
        Accounts::username()
            .signup()
            .signup_profile::<Profile>(PROFILES, form)
    };
    site(accounts()).mount(profiles()).project(root.path())?;
    for invalid in [
        site(accounts()),
        site(accounts()).mount(profiles().read_only()),
        site(accounts().signup_profile::<Profile>(PROFILES, fields())).mount(profiles()),
        site(signup(Form::new())).mount(profiles()),
        site(signup(fields().field(Input::text("owner")))).mount(profiles()),
        site(signup(fields().field(Input::text("permissions")))).mount(profiles()),
        site(signup(
            Form::new().field(Input::for_create(Profile::NICKNAME)),
        ))
        .mount(profiles()),
        site(signup(
            Form::new().field(Input::boolean("badge").required()),
        ))
        .mount(profiles()),
        site(signup(
            Form::new().field(Input::text("badge").secret().required()),
        ))
        .mount(profiles()),
        site(
            Accounts::username()
                .signup()
                .signup_profile::<Note>("notes", Form::new().field(Input::for_create(Note::TITLE))),
        )
        .mount(Resource::<Note>::new().name("notes").api("/notes/")),
    ] {
        assert!(matches!(
            invalid.project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn failed_profile_writer_rolls_back_account_and_can_retry_as_new_actor() -> Result<()> {
    let root = tempfile::tempdir()?;
    let profiles = profiles().on_create(|view| async move {
        let fail = view.input().text("badge")? == "reject";
        let saved = view.save().await?;
        if fail {
            return Err(Error::field("badge", "bad_badge"));
        }
        Ok(saved)
    });
    let project = App::new("Club")
        .accounts(accounts())
        .mount(profiles)
        .api_only()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let auth = app.auth()?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    assert!(matches!(
        auth.signup("direct", &password, "").await,
        Err(Error::Forbidden)
    ));
    let local = auth.create_user("local", &password).await?;
    let mut client = app.client();
    let payload =
        |badge: &str| json!({"username":"new-user","password":password,"badge":badge,"years":4});
    client
        .post_json("/api/auth/signup/", payload(" reject "))
        .await?
        .expect_status(422);
    assert!(matches!(
        auth.find_user("new-user").await,
        Err(Error::NotFound)
    ));
    assert!(app.audit(PROFILES, 1).await?.is_empty());
    let created = client
        .post_json("/api/auth/signup/", payload(" badge "))
        .await?
        .expect_status(201)
        .json()?;
    assert!(created.get("badge").is_none());
    assert_ne!(created["id"], local.id.to_string());
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"new-user","password":password}),
        )
        .await?
        .expect_status(200);
    let page = client.get("/profiles/").await?.expect_status(200).json()?;
    assert_eq!(
        page["items"],
        json!([{"id":"1","badge":"badge","years":"4","version":1}])
    );
    let audit = app.audit(PROFILES, 1).await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].actor_id, created["id"].as_str().unwrap());
    app.close().await;
    Ok(())
}
