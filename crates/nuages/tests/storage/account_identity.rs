//! A public UUID is the actual foreign key on application rows. The legacy
//! principal remains confined to trusted credential administration.
use nuages::prelude::*;
use serde_json::json;
use std::str::FromStr;

mod transition;

struct Login;
impl Entity for Login {
    const TABLE: &'static str = "login_principal";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
}

struct Person;
impl Entity for Person {
    const TABLE: &'static str = "public_person";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
    const KEY_KIND: Kind = Kind::UuidKey;
}

#[derive(Model)]
#[model(name = "desk.Team", table = "identity_team")]
struct Team {
    id: Key<Self>,
    label: String,
}

#[derive(Model)]
#[model(name="desk.Access",table="identity_access",scope=team,unique(team,user))]
struct Access {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    team: Ref<Team>,
    #[column(on_delete=Restrict)]
    user: UuidRef<Person>,
    #[column(default = true)]
    enabled: bool,
}

#[derive(Model)]
#[model(name="desk.Draft",table="identity_draft",scope=team,audit=Required)]
#[schema(fields(id, author(fields(id, username)), title, version))]
struct Draft {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    team: Ref<Team>,
    #[column(from_actor,on_delete=Restrict)]
    author: UuidRef<Person>,
    title: String,
    version: Revision,
}
impl Policy for Draft {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        actor
            .and_then(Actor::uuid_key_for::<Person>)
            .map_or_else(Filter::none, |id| Self::AUTHOR.belongs_to(id))
    }
    fn can_create(actor: &Actor) -> bool {
        actor.organization_role::<Team>() == Some("editor")
    }
    fn allows(&self, actor: &Actor, _: Action) -> bool {
        actor.uuid_key_for::<Person>() == Some(self.author.id())
    }
}
#[derive(Model)]
#[model(name = "desk.Mention", table = "identity_mention", index(person))]
struct Mention {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    person: Option<UuidRef<Person>>,
}

#[derive(Model)]
#[model(name = "reports.Batch", table = "identity_report_batch")]
struct Batch {
    id: Key<Self>,
    total: i64,
}

#[derive(Model)]
#[model(name = "archive.Entry", table = "identity_archive_entry")]
struct Entry {
    id: Key<Self>,
    label: String,
}

fn accounts() -> Accounts {
    Accounts::username()
        .user_model::<Login>()
        .signup()
        .local_mailbox()
        .reset_url("/restore")
        .api_tokens("identity.site")
}
fn directory(url: Option<&str>, accounts: Accounts) -> App {
    let app = App::new("Directory")
        .api_only()
        .origin("https://identity.example.test")
        .accounts(accounts)
        .commands()
        .route(
            Route::get(
                "identity.me",
                "/who/",
                || json!({"type":"string"}),
                |ctx| async move {
                    let cmd = ctx.command().await?;
                    let id = cmd.actor().public_id();
                    cmd.commit().await?;
                    ctx.json(id)
                },
            )
            .api_token(),
        );
    if let Some(url) = url {
        app.database_url(url)
    } else {
        app
    }
}
fn site(url: Option<&str>) -> App {
    directory(url, accounts().uuid_identity::<Person>())
        .account_display(|id, name| format!("{name} ({id})"))
        .profile_route("identity.page")
        .route(Route::page("identity.page", "/profile/", |_| async {
            Response::html(200, String::new())
        }))
        .route(Route::get(
            "identity.card",
            "/card/",
            || json!({"type":"object"}),
            |ctx| async move { ctx.json(ctx.account_display().ok_or(Error::LoginRequired)?) },
        ))
        .model::<Mention>()
        .mount(
            Resource::<Draft>::new()
                .api("/teams/{org}/drafts/")
                .membership(Draft::TEAM, Access::USER, Access::ENABLED, |_| {
                    Some("editor")
                }),
        )
}

async fn fresh_install(url: Option<String>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    // The directory already has one login, but no public UUIDs or app
    // references. Installing the desk must backfill that login too.
    let original = directory(url.as_deref(), accounts()).project(dir.path())?;
    original.migrations().make()?;
    original.migration_command("apply").await?;
    let app = original.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let existing = app.auth()?.create_user("manager", &password).await?;
    assert!(existing.key_for::<Login>().is_some());
    app.close().await;

    let project = site(url.as_deref()).project(dir.path())?;
    let spec = project.describe();
    let props = |path: &str, method: &str, status: &str| {
        spec["paths"][path][method]["responses"][status]["content"]["application/json"]["schema"]["properties"].clone()
    };
    assert_eq!(
        props("/api/auth/signup/", "post", "201")["id"]["format"],
        "uuid"
    );
    assert_eq!(
        props("/api/session/", "get", "200")["user"]["anyOf"][0]["properties"]["id"]["format"],
        "uuid"
    );
    assert_eq!(
        props("/teams/{org}/drafts/{id}/", "get", "200")["author"]["properties"]["id"]["format"],
        "uuid"
    );
    project.migrations().make()?;
    // Install two independent apps in the opposite order to a fresh plan.
    // The numbered prefix contains the UUID tables. Neither named target
    // requires the other, but the second completes the installed schema.
    let project = site(url.as_deref())
        .model::<Batch>()
        .model::<Entry>()
        .project(dir.path())?;
    let files = project.migrations();
    files.make_app(&AppMigration::new("reports", "batch"))?;
    files.make_app(&AppMigration::new("archive", "entry"))?;
    let first = project.migration_app("plan", "reports", "batch").await?;
    assert!(!first.contains("Verify UUID account references"));
    project.migration_app("apply", "reports", "batch").await?;
    let last = project.migration_app("plan", "archive", "entry").await?;
    assert!(last.contains("Verify UUID account references"));
    let status = project.migration_command("status").await?;
    assert!(status.contains("UUID identity preparation pending"));
    project.migration_app("apply", "archive", "entry").await?;
    let status = project.migration_command("status").await?;
    assert!(status.contains("UUID identities active"));
    // A retry after a committed schema and an interrupted identity step
    // still needs reconciliation, even with no DDL left to run.
    let retry = project.migration_app("plan", "archive", "entry").await?;
    assert!(retry.contains("Verify UUID account references"));
    // Startup and the first signup must work without an extra full apply.
    let app = project.start().await?;
    let manager = app.auth()?.find_user("manager").await?;
    assert_eq!(manager.id, existing.id);
    let public = manager.uuid_key_for::<Person>().unwrap();
    let mut client = app.client();
    let credentials = json!({"username":"reporter","password":password});
    let signup = client
        .post_json("/api/auth/signup/", credentials.clone())
        .await?
        .expect_status(201)
        .json()?;
    let id = UuidKey::<Person>::from_str(signup["id"].as_str().unwrap())?;
    assert_ne!(id, public);
    assert_eq!(&id.to_string()[14..15], "4");
    let auth = app.auth()?;
    let actor = auth.find_user("reporter").await?;
    assert_eq!(actor.public_id(), ObjectId::from(id));
    assert_eq!(actor.uuid_key_for::<Person>(), Some(id));
    assert!(actor.key_for::<Login>().is_none());
    assert_eq!(serde_json::to_value(&actor)?, signup);
    assert_eq!(
        client
            .post_json("/api/auth/login/", credentials)
            .await?
            .expect_status(200)
            .json()?["user"],
        signup
    );
    assert_eq!(client.get("/api/session/").await?.json()?["user"], signup);
    // API-only installation drops the HTML route and the profile link.
    let card = client.get("/card/").await?.expect_status(200).json()?;
    assert_eq!(
        card,
        json!({"id":id,"username":"reporter","display_name":format!("reporter ({id})"),"profile_url":null})
    );
    let mut cmd = app.command_uuid(id).await?;
    let team = cmd.insert(vec![Team::LABEL.set("Local".into())]).await?.id;
    cmd.scope(team)?;
    cmd.insert(vec![Access::USER.set(UuidRef::new(id))]).await?;
    cmd.commit().await?;
    let path = format!("/teams/{team}/drafts/");
    client
        .post_json(&path, json!({"title":"Wrong","author":"1"}))
        .await?
        .expect_status(403);
    let draft = client
        .post_json(&path, json!({"title":"Report"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(draft["author"], signup);
    let item = format!("{path}{}/", draft["id"].as_str().unwrap());
    assert_eq!(client.get(&path).await?.json()?["items"], json!([draft]));
    client
        .patch_json(&item, json!({"title":"Revised","version":1}))
        .await?
        .expect_status(200);
    // Only the public UUID and the configured Rust account type may select
    // a local operator. Resolve the organization on the same read view.
    struct Alias;
    impl Entity for Alias {
        const TABLE: &'static str = Person::TABLE;
        const COLUMNS: &'static [&'static str] = Person::COLUMNS;
        const KEY_KIND: Kind = Person::KEY_KIND;
    }
    let wrong = id.to_string().parse::<UuidKey<Alias>>()?;
    assert!(matches!(
        app.snapshot_for(wrong).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        app.snapshot_for(Key::<Person>::new(actor.id)?).await,
        Err(Error::Forbidden)
    ));
    let mut report = app.snapshot_for(id).await?;
    assert!(report.is_read_only());
    assert_eq!(report.actor().uuid_key_for::<Person>(), Some(id));
    assert_eq!(
        report
            .resource::<Draft>(Draft::NAME)?
            .in_organization(team)
            .count()
            .await?,
        1
    );
    report.commit().await?;
    let history = app.audit(Draft::NAME, 1).await?;
    assert_eq!(history.len(), 2);
    assert!(history.iter().all(|a| a.actor_id == id.to_string()));
    let token = auth
        .issue_api_token(actor.id, &["identity.me"], 600)
        .await?
        .into_secret();
    let header = format!("Bearer {token}");
    let mut external = app.client();
    assert_eq!(
        external
            .raw("GET", "/who/", &[("authorization", &header)], b"")
            .await?
            .expect_status(200)
            .json()?,
        signup["id"]
    );
    app.close().await;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let manager = app.auth()?.find_user("manager").await?;
    assert_eq!(manager.uuid_key_for::<Person>(), Some(public));
    let mut cmd = app.command_uuid(id).await?;
    let member = cmd.membership(team, Access::USER, Access::ENABLED).await?;
    assert_eq!(member.user.id(), id);
    cmd.commit().await?;
    let mut external = app.client();
    external
        .raw("GET", "/who/", &[("authorization", &header)], b"")
        .await?
        .expect_status(200);
    app.auth()?.revoke_all(actor.id).await?;
    external
        .raw("GET", "/who/", &[("authorization", &header)], b"")
        .await?
        .expect_status(401);
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn fresh() -> Result<()> {
    fresh_install(None).await
}

#[tokio::test]
#[ignore = "run on an isolated database provided by ./db test"]
async fn isolated() -> Result<()> {
    fresh_install(Some(super::isolated::database_url()?)).await
}
