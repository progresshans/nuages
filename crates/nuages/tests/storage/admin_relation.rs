//! A proposal points at a selectable UUID event in the same office.
use nuages::{Client, prelude::*};
use serde_json::{Value, json};

mod assignments;
mod eligibility;

#[derive(Model)]
#[model(name = "choice.Office", table = "choice_office")]
struct Office {
    id: Key<Self>,
    name: String,
}

#[derive(Model)]
#[model(name = "choice.Member", table = "choice_member", scope = office, unique(office, account))]
struct Member {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    office: Ref<Office>,
    #[column(on_delete = Restrict)]
    account: Ref<User>,
    active: bool,
    manager: bool,
}

fn role(m: &Member) -> Option<&str> {
    Some(if m.manager { "manager" } else { "reader" })
}

fn manager(actor: &Actor) -> bool {
    actor.organization_role::<Office>() == Some("manager")
}

#[derive(Model)]
#[model(name = "choice.Event", table = "choice_event", scope = office)]
#[schema(fields(id, title, listed, active, version))]
struct Event {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    office: Ref<Office>,
    title: String,
    listed: bool,
    #[column(default = true)]
    active: bool,
    version: Revision,
}

impl Policy for Event {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::ACTIVE.eq(true)
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(manager) {
            fields.hide(Self::TITLE);
        }
        fields
    }
    const FIELD_MASKS: &'static [FieldMask<Self>] = &[
        Self::TITLE.hide_if(|row, _| row.title == "0 Hidden name"),
        Self::ID.hide_if(|row, _| row.title == "0 Hidden key"),
    ];
    fn can_create(actor: &Actor) -> bool {
        manager(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        manager(actor) && action == Action::Edit
    }
}

#[derive(Model)]
#[model(name = "choice.Proposal", table = "choice_proposal", scope = office, audit = Required)]
#[schema(fields(id, title, event, code(write_only), version))]
struct Proposal {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    office: Ref<Office>,
    title: String,
    #[column(on_delete = Restrict)]
    event: Option<UuidRef<Event>>,
    code: Option<String>,
    version: Revision,
}

impl Policy for Proposal {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
    fn can_manage(actor: &Actor) -> bool {
        manager(actor)
    }
    fn can_view_history(&self, actor: &Actor) -> bool {
        manager(actor)
    }
    fn can_create(actor: &Actor) -> bool {
        manager(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        action == Action::Edit || (action == eligibility::IMPORT && manager(actor))
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, fields| {
        if row.title == "Locked" {
            fields.deny_update(Self::EVENT);
        }
    });
}

schema!(Picker for Event, fields(id, title), read_only);
schema!(NoKey for Event, fields(title), read_only);

fn choices() -> Resource<Event> {
    Resource::new()
        .read_as::<Picker>()
        .narrow(|_| Event::LISTED.eq(true))
        .page_size(1)
}
fn proposals() -> Resource<Proposal> {
    Resource::new()
        .name("choice.proposals")
        .membership(Proposal::OFFICE, Member::ACCOUNT, Member::ACTIVE, role)
        .api("/api/{org}/proposals/")
        .pages("/forms/{org}/")
        .with_schema(Schema::new().field(Proposal::EVENT, FieldOptions::new().alias("session")))
}
fn app() -> App {
    let events = Resource::<Event>::new()
        .membership(Event::OFFICE, Member::ACCOUNT, Member::ACTIVE, role)
        .api("/api/{org}/events/");
    let desk = Admin::at("/desk/{org}/")
        .history()
        .column(Proposal::TITLE)
        .column(Proposal::EVENT)
        .relation(Proposal::EVENT, choices(), Event::TITLE);
    App::new("Office")
        .accounts(Accounts::username())
        .mount(events)
        .mount(assignments::resource())
        .admin_site_for::<Office>("/staff/{org}/")
        .template_in(
            "desk",
            "review.html",
            r#"{% if urls.pickers.session %}{{ urls.pickers.session|local_url }}{% endif %}
            {% for row in records %}
            {{ row.record.title }} · {{ row.record.session }}
            {% if row.links.pickers.session %}{{ row.links.pickers.session|local_url }}{% endif %}
            {% if row.links.history %}{{ row.links.history|local_url }}{% endif %}
            {% endfor %}"#,
        )
        .mount(proposals().admin(desk).admin_list_page_for(
            "review",
            "Review",
            manager,
            "desk/review.html",
        ))
}

#[test]
fn selectors_require_an_explicit_unambiguous_target() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let desk = || Admin::at("/desk/{org}/");
    let pick = || desk().relation(Proposal::EVENT, choices(), Event::TITLE);
    for bad in [
        proposals().admin(desk().relation(
            Proposal::EVENT,
            Resource::<Event>::new().read_only(),
            Event::TITLE,
        )),
        proposals().admin(desk().relation(
            Proposal::EVENT,
            Resource::<Event>::new().read_as::<NoKey>(),
            Event::TITLE,
        )),
        proposals().admin(pick().relation(Proposal::EVENT, choices(), Event::TITLE)),
        proposals()
            .relation(Proposal::EVENT, choices(), Event::TITLE)
            .admin(pick()),
        proposals()
            .admin(pick())
            .order_by_expr(Proposal::EVENT.asc()),
        proposals().admin(pick()).nested(Proposal::EVENT, choices()),
        proposals().nested_with_picker(
            Proposal::EVENT,
            Resource::<Event>::new().read_as::<NoKey>(),
            Event::TITLE,
        ),
        proposals()
            .nested_with_picker(Proposal::EVENT, choices(), Event::TITLE)
            .nested(Proposal::EVENT, choices()),
        proposals()
            .nested_with_picker(Proposal::EVENT, choices(), Event::TITLE)
            .admin(pick()),
    ] {
        let site = App::new("Office").accounts(Accounts::username()).mount(bad);
        assert!(matches!(site.project(dir.path()), Err(Error::Schema(_))));
    }
    Ok(())
}

async fn office(
    app: &Application,
    user: Key<User>,
    name: &str,
) -> Result<(Key<Office>, Key<Member>)> {
    let mut tx = app.transaction().await?;
    let office = tx.insert(vec![Office::NAME.set(name.into())]).await?;
    tx.scope(office.id)?;
    let member = tx
        .insert(vec![
            Member::ACCOUNT.set(Ref::new(user)),
            Member::ACTIVE.set(true),
            Member::MANAGER.set(true),
        ])
        .await?;
    tx.commit().await?;
    Ok((office.id, member.id))
}

async fn login(app: &Application, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"host","password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

async fn event(c: &mut Client, office: Key<Office>, title: &str, listed: bool) -> Result<String> {
    let data = c
        .post_json(
            &format!("/api/{office}/events/"),
            json!({"title":title,"listed":listed}),
        )
        .await?
        .expect_status(201)
        .json()?;
    Ok(data["id"].as_str().unwrap().to_owned())
}

async fn submit(c: &mut Client, path: &str, form: &[(&str, &str)], status: u16) -> Result<String> {
    let response = c.post_form(path, form).await?.expect_status(status);
    Ok(response
        .text()?
        .replace("&#x2f;", "/")
        .replace("&amp;", "&"))
}

#[tokio::test]
async fn choosing_a_target_and_saving_it_recheck_both_policies() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = app().project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let site = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = site.auth()?.create_user("host", &password).await?;
    site.auth()?.set_staff(actor.id, true).await?;
    let user = actor.key_for::<User>().unwrap();
    let (a, member) = office(&site, user, "A").await?;
    let (b, _) = office(&site, user, "B").await?;
    let mut c = login(&site, &password).await?;
    let alpha = event(&mut c, a, "Alpha <hall>", true).await?;
    let bravo = event(&mut c, a, "Bravo", true).await?;
    let foreign = event(&mut c, b, "0 Foreign", true).await?;
    let unlisted = event(&mut c, a, "0 Not listed", false).await?;
    let inactive = event(&mut c, a, "0 Archived", true).await?;
    c.patch_json(
        &format!("/api/{a}/events/{inactive}/"),
        json!({"version":1,"active":false}),
    )
    .await?
    .expect_status(204);
    let no_name = event(&mut c, a, "0 Hidden name", true).await?;
    let no_key = event(&mut c, a, "Temporary", true).await?;
    c.patch_json(
        &format!("/api/{a}/events/{no_key}/"),
        json!({"version":1,"title":"0 Hidden key"}),
    )
    .await?
    .expect_status(200);

    let base = format!("/desk/{a}/");
    let add = format!("{base}add/");
    let api = format!("/api/{a}/proposals/");
    site.client()
        .get(&format!("{add}?pick=session&q=Alpha"))
        .await?
        .expect_status(401);
    let search = c
        .get(&format!("{add}?pick=session&q=Alpha"))
        .await?
        .expect_status(200);
    let en = format!("{add}?pick=session&q=Alpha&lang=en");
    assert!(
        search
            .text()?
            .replace("&#x2f;", "/")
            .replace("&amp;", "&")
            .contains(&en)
    );
    c.get(&en).await?.expect_status(200);
    let first = c.get(&add).await?.expect_status(200);
    let html = first.text()?;
    assert!(html.contains("Alpha &lt;hall&gt;") && html.contains(&alpha));
    assert!(html.contains("session:q") && !html.contains(&bravo));
    assert!(html.contains("pick=session&amp;page=2"));
    let draft = [
        ("title", "Unsaved <idea>"),
        ("session:q", ""),
        ("code", "do-not-echo"),
    ];
    let next = submit(&mut c, &format!("{add}?pick=session&page=2"), &draft, 200).await?;
    assert!(next.contains("Unsaved &lt;idea&gt;") && next.contains(&bravo));
    assert!(!next.contains("do-not-echo") && !next.contains(&alpha));
    assert!(!next.contains("page=3"));
    let filtered = c
        .get(&format!("{add}?pick=session&q=Bravo"))
        .await?
        .expect_status(200);
    assert!(filtered.text()?.contains(&bravo) && !filtered.text()?.contains(&alpha));
    let absent = UuidKey::<()>::new_v4()?.to_string();
    let assigned = assignments::exercise(
        &mut c,
        a,
        &alpha,
        &bravo,
        [&foreign, &unlisted, &inactive, &no_name, &no_key, &absent],
    )
    .await?;
    for forbidden in [&foreign, &unlisted, &inactive, &no_name, &no_key, &absent] {
        assert!(!html.contains(forbidden) && !next.contains(forbidden));
        let rejection = c
            .post_json(&api, json!({"title":"Forged","session":forbidden}))
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(rejection["errors"][0]["path"], json!(["session"]));
        assert_eq!(rejection["errors"][0]["code"], "invalid_value");
    }
    assert_eq!(c.get(&api).await?.json()?["items"], json!([]));
    let made = c
        .post_form(
            &add,
            &[
                ("title", "Panel"),
                ("session", &bravo),
                ("session:q", "Bravo"),
            ],
        )
        .await?
        .expect_status(303);
    assert_eq!(made.header("location"), Some(base.as_str()));
    let proposals = c.get(&api).await?.expect_status(200).json()?;
    let proposal = &proposals["items"][0];
    assert_eq!(proposal["session"], bravo);
    let id = proposal["id"].as_str().unwrap();
    let item = format!("{api}{id}/");
    let edit = format!("{base}{id}/change/");
    let regular = format!("/forms/{a}/{id}/edit/");
    let chosen = c.get(&edit).await?.expect_status(200);
    assert!(
        chosen
            .text()?
            .contains(&format!("value=\"{bravo}\" selected"))
    );
    let review = format!("{base}pages/review/");
    let home = format!("/staff/{a}/");
    for path in [&base, &home] {
        assert!(
            c.get(path)
                .await?
                .expect_status(200)
                .text()?
                .replace("&#x2f;", "/")
                .contains(&review)
        );
    }
    let history = format!("{base}{id}/history/");
    let screen = c.get(&review).await?.expect_status(200);
    let page = screen.text()?.replace("&#x2f;", "/");
    assert!(page.contains("Panel") && page.contains("Bravo") && !page.contains(&bravo));
    for path in [
        format!("{add}?pick=session"),
        format!("{edit}?pick=session"),
        history.clone(),
    ] {
        assert!(page.contains(&path));
        c.get(&path).await?.expect_status(200);
    }
    assert!(c.get(&base).await?.text()?.contains("Bravo"));
    let search = submit(
        &mut c,
        &format!("{edit}?pick=session"),
        &[
            ("version", "1"),
            ("session", &bravo),
            ("session:q", "Alpha"),
            ("title", "In progress"),
        ],
        200,
    )
    .await?;
    assert!(search.contains(&alpha) && search.contains(&bravo) && search.contains("In progress"));
    assert_eq!(c.get(&item).await?.json()?, *proposal);

    // Revoke a once visible choice without changing the proposal. Neither
    // the old browser form nor a direct API assignment can write it again.
    let event_url = format!("/api/{a}/events/{bravo}/");
    c.patch_json(&event_url, json!({"version":1,"listed":false}))
        .await?
        .expect_status(200);
    assignments::revoked(&mut c, a, &assigned, &bravo).await?;
    let forged = [
        ("version", "1"),
        ("title", "Forged"),
        ("session", bravo.as_str()),
    ];
    for path in [&edit, &regular] {
        let rejected = submit(&mut c, path, &forged, 422).await?;
        assert!(!rejected.contains(&bravo) && !rejected.contains("Bravo"));
    }
    for url in [&base, &edit, &regular, &item, &api] {
        let shown = c.get(url).await?.expect_status(200);
        assert!(!shown.text()?.contains(&bravo) && !shown.text()?.contains("Bravo"));
    }
    c.patch_json(&item, json!({"version":1,"title":"Forged","session":bravo}))
        .await?
        .expect_status(422);
    let masked = c.get(&item).await?.json()?;
    assert_eq!(masked["title"], "Panel");
    assert_eq!(masked["session"], Value::Null);
    assert_eq!(
        site.audit("choice.proposals", id.parse().unwrap())
            .await?
            .len(),
        1
    );
    submit(
        &mut c,
        &edit,
        &[("title", "Retained"), ("session", "keep"), ("version", "1")],
        303,
    )
    .await?;
    c.patch_json(&event_url, json!({"version":2,"listed":true}))
        .await?
        .expect_status(200);
    assert_eq!(c.get(&item).await?.json()?["session"], bravo);
    c.patch_json(&item, json!({"version":1,"session":alpha}))
        .await?
        .expect_status(409);
    submit(
        &mut c,
        &edit,
        &[("title", "Clear"), ("session", ""), ("version", "2")],
        303,
    )
    .await?;
    assert_eq!(c.get(&item).await?.json()?["session"], Value::Null);
    c.patch_json(&item, json!({"version":3,"title":"Locked","session":alpha}))
        .await?
        .expect_status(200);
    let locked = c.get(&review).await?.expect_status(200);
    let html = locked.text()?.replace("&#x2f;", "/");
    assert!(html.contains(&format!("{add}?pick=session")));
    assert!(!html.contains(&format!("{edit}?pick=session")));
    c.get(&format!("{edit}?pick=session&q=Alpha"))
        .await?
        .expect_status(403);
    c.patch_json(&item, json!({"version":4,"title":"Try","session":bravo}))
        .await?
        .expect_status(403);
    c.patch_json(&item, json!({"version":4,"title":"Unlock"}))
        .await?
        .expect_status(200);

    let mut tx = site.transaction().await?;
    tx.scope(a)?;
    tx.update(
        &QuerySet::new(Filter::all()),
        member,
        None,
        vec![Member::MANAGER.set(false)],
    )
    .await?;
    tx.commit().await?;
    c.get(&edit).await?.expect_status(403);
    c.get(&review).await?.expect_status(403);
    c.get(&history).await?.expect_status(403);
    for path in [&base, &home] {
        assert!(
            !c.get(path)
                .await?
                .expect_status(200)
                .text()?
                .replace("&#x2f;", "/")
                .contains(&review)
        );
    }
    c.get(&format!("/desk/{b}/pages/review/"))
        .await?
        .expect_status(200);
    assert!(
        c.get(&format!("/desk/{b}/add/"))
            .await?
            .expect_status(200)
            .text()?
            .contains(&foreign)
    );
    for url in [&base, &regular, &item] {
        let read = c.get(url).await?.expect_status(200);
        assert!(!read.text()?.contains(&alpha) && !read.text()?.contains("Alpha"));
    }
    c.patch_json(&item, json!({"version":5,"title":"Masked","session":alpha}))
        .await?
        .expect_status(422);
    c.patch_json(&item, json!({"version":5,"title":"Title only"}))
        .await?
        .expect_status(200);
    site.close().await;

    let only = app().api_only().project(dir.path())?.start().await?;
    let mut c = login(&only, &password).await?;
    c.get(&edit).await?.expect_status(404);
    c.get(&review).await?.expect_status(404);
    assert!(!c.get(&item).await?.text()?.contains(&alpha));
    c.patch_json(&item, json!({"version":6,"session":alpha}))
        .await?
        .expect_status(422);
    only.close().await;
    Ok(())
}
