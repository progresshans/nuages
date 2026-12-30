//! The first release has a real integer account FK and organization
//! membership. Preparation adds public keys while those old models still run.
use super::*;

#[derive(Model)]
#[model(name="desk.Access",table="identity_access",scope=team,unique(team,user))]
struct PreviousAccess {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    team: Ref<Team>,
    #[column(on_delete=Restrict)]
    user: Ref<Login>,
    #[column(default = true)]
    enabled: bool,
}

#[derive(Model)]
#[model(name="desk.Draft",table="identity_draft",scope=team,audit=Required)]
#[schema(fields(id, author(fields(id, username)), title, version))]
struct PreviousDraft {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    team: Ref<Team>,
    #[column(on_delete=Restrict,from_actor)]
    author: Ref<Login>,
    title: String,
    version: Revision,
}
impl Policy for PreviousDraft {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        actor
            .and_then(Actor::key_for::<Login>)
            .map_or_else(Filter::none, |id| Self::AUTHOR.belongs_to(id))
    }
    fn can_create(actor: &Actor) -> bool {
        actor.organization_role::<Team>() == Some("editor")
    }
}

#[derive(Model)]
#[model(name = "desk.Mention", table = "identity_mention", index(person))]
struct PreviousMention {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    person: Option<Ref<Login>>,
}

fn previous(url: Option<&str>, accounts: Accounts) -> App {
    directory(url, accounts).model::<PreviousMention>().mount(
        Resource::<PreviousDraft>::new()
            .api("/teams/{org}/drafts/")
            .membership(
                PreviousDraft::TEAM,
                PreviousAccess::USER,
                PreviousAccess::ENABLED,
                |_| Some("editor"),
            ),
    )
}

fn edits() -> [Upgrade; 3] {
    [
        Upgrade::account_uuid::<Draft>("author"),
        Upgrade::account_uuid::<Access>("user"),
        Upgrade::account_uuid::<Mention>("person"),
    ]
}

async fn transition(url: Option<String>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let url = url.as_deref();
    let original = previous(url, accounts()).project(dir.path())?;
    let first = original.migrations().make()?.unwrap();
    let saved = std::fs::read(&first)?;
    let current = site(url).project(dir.path())?;
    assert!(current.migrations().make_with(&edits()).is_err());
    original.migration_command("apply").await?;
    let app = original.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let auth = app.auth()?;
    let old = auth.create_user("author", &password).await?;
    auth.provision_staff(old.id, "writers", "desk.write")
        .await?;
    auth.set_verified_email(old.id, "author@example.test")
        .await?;
    let owner = old.key_for::<Login>().unwrap();
    let session = auth
        .login(&auth.session(None).await?, "author", &password)
        .await?;
    let mut cmd = app.command(owner).await?;
    let team = cmd.insert(vec![Team::LABEL.set("Office".into())]).await?.id;
    let absent = cmd
        .insert(vec![PreviousMention::PERSON.set(None)])
        .await?
        .id
        .to_string();
    cmd.scope(team)?;
    let membership = cmd
        .insert(vec![PreviousAccess::USER.set(Ref::new(owner))])
        .await?
        .id
        .to_string();
    cmd.commit().await?;
    let mut client = app.client();
    let credentials = json!({"username":"author","password":password});
    client
        .post_json("/api/auth/login/", credentials.clone())
        .await?
        .expect_status(200);
    let path = format!("/teams/{team}/drafts/");
    let early = client
        .post_json(&path, json!({"title":"Existing"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(early["author"]["id"], owner.to_string());
    let audit = app.audit(Draft::NAME, 1).await?.remove(0);
    assert_eq!(audit.actor_id, owner.to_string());
    app.close().await;

    let prepare =
        previous(url, accounts().prepare_uuid_identity::<Person>()).project(dir.path())?;
    prepare.migrations().make()?;
    prepare.migration_command("apply").await?;
    let app = prepare.start().await?;
    let auth = app.auth()?;
    let preserved = auth.existing_session(session.token()).await?.unwrap();
    assert_eq!(preserved.actor().unwrap().key_for::<Login>(), Some(owner));
    // An ordinary sign-up during preparation needs a UUID at activation too.
    let late = auth.create_user("late", &password).await?;
    let mut tx = app.transaction().await?;
    let mentioned = tx
        .insert(vec![
            PreviousMention::PERSON.set(Some(Ref::new(late.key_for::<Login>().unwrap()))),
        ])
        .await?
        .id
        .to_string();
    tx.commit().await?;
    auth.set_active(late.id, false).await?;
    auth.request_reset("author").await?;
    let proof = auth.take_mail().unwrap();
    let token = auth
        .issue_api_token(old.id, &["identity.me"], 600)
        .await?
        .into_secret();
    app.close().await;

    assert!(current.migrations().make().is_err());
    assert!(current.migrations().make_with(&edits()[..2]).is_err());
    current.migrations().make_with(&edits())?.unwrap();
    current.migration_command("plan").await?;
    current.migration_command("apply").await?;
    assert!(current.migrations().make()?.is_none());
    assert_eq!(std::fs::read(first)?, saved);
    let app = current.start().await?;
    let auth = app.auth()?;
    assert!(auth.existing_session(session.token()).await?.is_none());
    assert!(
        auth.reset_password(&proof.token, &password, &password)
            .await
            .is_err()
    );
    let mut client = app.client();
    client
        .raw(
            "GET",
            "/who/",
            &[("authorization", &format!("Bearer {token}"))],
            b"",
        )
        .await?
        .expect_status(401);
    let actor = auth.find_user("author").await?;
    let id = actor.uuid_key_for::<Person>().unwrap();
    assert!(actor.is_staff() && actor.can("desk.write"));
    assert_eq!(actor.id, old.id);
    assert!(matches!(app.command(owner).await, Err(Error::Forbidden)));
    let late_id = auth
        .find_user("late")
        .await?
        .uuid_key_for::<Person>()
        .unwrap();
    assert_ne!(late_id, id);
    assert!(matches!(
        app.command_uuid(late_id).await,
        Err(Error::LoginRequired)
    ));
    let mut cmd = app.command_uuid(id).await?;
    let member = cmd.membership(team, Access::USER, Access::ENABLED).await?;
    assert_eq!(member.id.to_string(), membership);
    assert_eq!(member.user.id(), id);
    let all = QuerySet::<Mention>::new(Filter::all());
    assert!(
        cmd.get(&all, absent.parse::<UuidKey<Mention>>()?)
            .await?
            .person
            .is_none()
    );
    assert_eq!(
        cmd.get(&all, mentioned.parse::<UuidKey<Mention>>()?)
            .await?
            .person
            .unwrap()
            .id(),
        late_id
    );
    assert!(matches!(
        cmd.insert(vec![Access::USER.set(UuidRef::new(id))]).await,
        Err(Error::Duplicate)
    ));
    cmd.rollback().await?;
    let history = app.audit(Draft::NAME, 1).await?;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].actor_id, id.to_string());
    assert_eq!(history[0].request_id, audit.request_id);
    assert_eq!(history[0].scope, audit.scope);
    let logged = client
        .post_json("/api/auth/login/", credentials)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(logged["user"]["id"], id.to_string());
    let item = format!("{path}1/");
    let result = client.get(&item).await?.expect_status(200).json()?;
    assert_eq!(result["author"], logged["user"]);
    assert_eq!(result["version"], early["version"]);
    client
        .patch_json(&item, json!({"title":"Revised","version":1}))
        .await?
        .expect_status(200);
    let next = client
        .post_json(&path, json!({"title":"New"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(next["id"], "2");
    let fresh = auth
        .login(&auth.session(None).await?, "author", &password)
        .await?;
    app.close().await;
    current.migration_command("apply").await?;
    let app = current.start().await?;
    let auth = app.auth()?;
    assert_eq!(
        auth.existing_session(fresh.token())
            .await?
            .unwrap()
            .actor()
            .unwrap()
            .uuid_key_for::<Person>(),
        Some(id)
    );
    assert_eq!(app.audit(Draft::NAME, 1).await?.len(), 2);
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn from_integer() -> Result<()> {
    transition(None).await
}

#[tokio::test]
#[ignore = "run on an isolated database provided by ./db test"]
async fn isolated() -> Result<()> {
    transition(Some(super::super::isolated::database_url()?)).await
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn identity_upgrade_replays_on_empty_storage_but_cannot_be_flattened_by_a_merge() -> Result<()>
{
    use std::{collections::BTreeMap, ffi::OsString, fs, path::Path};
    fn files(path: &Path) -> Result<BTreeMap<OsString, Vec<u8>>> {
        let mut files = BTreeMap::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            files.insert(entry.file_name(), fs::read(entry.path())?);
        }
        Ok(files)
    }
    #[derive(Model)]
    #[model(name = "desk.Other", table = "identity_other")]
    struct Other {
        id: Key<Self>,
        label: String,
    }
    let source = tempfile::tempdir()?;
    let branch = tempfile::tempdir()?;
    let source_files = source.path().join("migrations");
    let branch_files = branch.path().join("migrations");
    previous(None, accounts())
        .project(source.path())?
        .migrations()
        .make()?;
    let prepare = || previous(None, accounts().prepare_uuid_identity::<Person>());
    prepare().project(source.path())?.migrations().make()?;
    fs::create_dir(&branch_files)?;
    for (name, bytes) in files(&source_files)? {
        fs::write(branch_files.join(name), bytes)?;
    }
    prepare()
        .model::<Other>()
        .project(branch.path())?
        .migrations()
        .make()?;
    let current = site(None).project(source.path())?;
    current.migrations().make_with(&edits())?;
    let before = files(&source_files)?;
    let peer = files(&branch_files)?;
    let combined = site(None).model::<Other>().project(branch.path())?;
    assert!(matches!(
        combined.migrations().merge_from(&source_files),
        Err(Error::Schema(_))
    ));
    assert_eq!(files(&source_files)?, before);
    assert_eq!(files(&branch_files)?, peer);

    // No earlier app touched this DB. All three releases have to install
    // in one pass, including creation of the first credential and owner FK.
    current.migration_command("apply").await?;
    let app = current.start().await?;
    let actor = app
        .auth()?
        .create_user("first", &UuidKey::<()>::new_v4()?.to_string())
        .await?;
    let key = actor.uuid_key_for::<Person>().unwrap();
    let mut command = app.command_uuid(key).await?;
    let mention = command
        .insert(vec![Mention::PERSON.set(Some(UuidRef::new(key)))])
        .await?;
    assert_eq!(mention.person.unwrap().id(), key);
    command.commit().await?;
    app.close().await;
    assert_eq!(files(&source_files)?, before);
    Ok(())
}
