//! Exercise the rendered selection protocol, including a late failure
//! after the edit hook has already saved a row.
use nuages::{Client, prelude::*};
use serde_json::{Value, json};

const LIST: &str = "/desk/";
const EDIT: &str = "/desk/edit-list/";
const API: &str = "/api/slots/";
const CLOSE: Action = Action::named("close");

#[derive(Model)]
#[model(name = "schedule.Slot", table = "schedule_slot", audit = Required)]
#[schema(fields(id, title, room, seats, live, version))]
struct Slot {
    id: UuidKey<Self>,
    title: String,
    room: Option<String>,
    #[column(min = 1)]
    seats: i64,
    #[column(default = true)]
    live: bool,
    version: Revision,
}

impl Policy for Slot {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(actor: &Actor) -> bool {
        Self::can_manage(actor)
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
    fn can_manage(actor: &Actor) -> bool {
        actor.can("schedule.edit")
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        Self::can_manage(actor)
            && self.title != "Locked"
            && (action == Action::Edit || action == CLOSE)
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, fields| {
        if row.title == "Private" {
            fields.hide(Self::ROOM);
        }
    });
}

fn slots() -> Resource<Slot> {
    Resource::new().api(API).with_schema(
        Schema::new()
            .field(Slot::TITLE, FieldOptions::new().alias("headline"))
            .update_inputs(
                Form::new()
                    .field(Input::boolean("notify"))
                    .validate_with(|values| {
                        if values.get("headline").is_some_and(|v| v == "Invalid") {
                            return Err(Error::field("headline", "invalid_value"));
                        }
                        Ok(())
                    }),
            ),
    )
}

fn desk() -> Admin<Slot> {
    Admin::at(LIST)
        .column(Slot::TITLE)
        .column(Slot::SEATS)
        .column(Slot::ROOM)
        .column(Slot::LIVE)
        .list_edit(Slot::TITLE)
        .list_edit(Slot::SEATS)
        .list_edit(Slot::ROOM)
        .list_edit(Slot::LIVE)
}

async fn create(client: &mut Client, title: &str) -> Result<String> {
    let response = client
        .post_json(
            API,
            json!({
                "headline":title, "seats":"8", "room":"West", "live":true,
            }),
        )
        .await?
        .expect_status(201);
    Ok(response.json()?["id"].as_str().unwrap().to_owned())
}

async fn read(client: &mut Client, id: &str) -> Result<Value> {
    client
        .get(&format!("{API}{id}/"))
        .await?
        .expect_status(200)
        .json()
}

#[tokio::test]
async fn selected_rows_their_audit_and_notifications_commit_together() -> Result<()> {
    let root = tempfile::tempdir()?;
    let slots = slots()
        .admin(desk().bulk_action(CLOSE))
        .action(CLOSE, "close", |_| Ok(vec![Slot::LIVE.set(false)]))
        .notify_on_update()
        .on_update(|view| async move {
            assert!(view.input().get("notify").is_none());
            let refused = view.input().get("headline").is_some_and(|v| v == "Blocked");
            let saved = view.save().await?;
            if refused {
                return Err(Error::field("headline", "invalid_value"));
            }
            Ok(saved)
        });
    let project = App::new("Schedule")
        .connections(1)
        .accounts(Accounts::username())
        .mount(slots)
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = app.auth()?.create_user("coordinator", &password).await?;
    app.auth()?
        .provision_staff(actor.id, "coordinators", "schedule.edit")
        .await?;
    let mut browser = app.client();
    browser.get(EDIT).await?.expect_status(401);
    browser
        .post_json(
            "/api/auth/login/",
            json!({"username":"coordinator","password":password}),
        )
        .await?
        .expect_status(200);
    let mut ids = [
        create(&mut browser, "Opening").await?,
        create(&mut browser, "Closing").await?,
    ];
    ids.sort();
    let [a, b] = ids;
    let original = read(&mut browser, &a).await?;
    let untouched = read(&mut browser, &b).await?;
    let private = create(&mut browser, "Private").await?;
    let locked = create(&mut browser, "Locked").await?;
    let list = browser.get(LIST).await?.expect_status(200);
    let html = list.text()?.replace("&#x2f;", "/");
    assert!(html.contains(EDIT) && html.contains("/desk/close-selected/"));
    let editor = browser.get(EDIT).await?.expect_status(200);
    let html = editor.text()?;
    assert!(html.contains(&format!("row:{a}:headline")));
    assert!(html.contains(&format!("row:{b}:room:blank")));
    assert!(!html.contains(&format!("row:{private}:room")));
    assert!(!html.contains(&locked));
    assert!(!html.contains(&format!("row:{a}:notify")));
    let first = format!("{a}:1");
    let second = format!("{b}:1");
    let title = format!("row:{a}:headline");
    let other = format!("row:{b}:headline");
    let seats = format!("row:{b}:seats");
    let room = format!("row:{a}:room");
    let blank = format!("{room}:blank");
    let jobs = app.jobs().unwrap();
    let key = a.parse::<UuidKey<Slot>>()?;

    for (selector, field, value, status) in [
        (second.clone(), seats.as_str(), "0", 422),
        (second.clone(), other.as_str(), "Blocked", 422),
        (second.clone(), other.as_str(), "Invalid", 422),
        (format!("{b}:3"), other.as_str(), "Changed", 409),
    ] {
        let result = browser
            .post_form(
                EDIT,
                &[
                    ("selected", &first),
                    (&title, "Keep <mine>"),
                    ("selected", &selector),
                    (field, value),
                ],
            )
            .await?
            .expect_status(status);
        let html = result.text()?;
        assert!(html.contains("Keep &lt;mine&gt;"));
        assert!(html.contains(&format!("href=\"#row-{b}\"")));
        assert!(html.contains(&format!("value=\"{selector}\" checked")));
        if status == 422 {
            assert!(html.contains(&format!("aria-describedby=\"field-{field}-info\"")));
            assert!(html.contains(&format!("href=\"#field-{field}\"")));
        } else {
            assert!(!html.contains("href=\"#field-row:"));
        }
        assert_eq!(read(&mut browser, &a).await?, original);
        assert_eq!(read(&mut browser, &b).await?, untouched);
        assert_eq!(app.audit_key(Slot::NAME, key).await?.len(), 1);
        assert!(!jobs.deliver_one().await?);
    }
    for (id, name) in [
        (&locked, "headline"),
        (&private, "room"),
        (&b, "host"),
        (&b, "notify"),
        (&b, "title"),
    ] {
        browser
            .post_form(
                EDIT,
                &[
                    ("selected", &first),
                    (&title, "Discard"),
                    ("selected", &format!("{id}:1")),
                    (&format!("row:{id}:{name}"), "forged"),
                ],
            )
            .await?
            .expect_status(403);
    }
    browser
        .post_form(
            EDIT,
            &[
                ("selected", &first),
                ("selected", &first),
                (&title, "Duplicate"),
            ],
        )
        .await?
        .expect_status(400);
    browser
        .post_form(EDIT, &[(&title, "Unchecked")])
        .await?
        .expect_status(422);
    let saved = browser
        .post_form(
            EDIT,
            &[
                ("selected", &first),
                (&room, ""),
                (&blank, "empty"),
                (&other, "Unchecked"),
            ],
        )
        .await?
        .expect_status(303);
    assert_eq!(saved.header("location"), Some(LIST));
    let current = read(&mut browser, &a).await?;
    assert_eq!(current["room"], "");
    assert_eq!(current["live"], true);
    assert_eq!(current["version"], 2);
    assert_eq!(read(&mut browser, &b).await?, untouched);
    browser
        .post_form(
            EDIT,
            &[
                ("selected", &second),
                (&seats, "12"),
                ("selected", &format!("{a}:2")),
                (&room, ""),
                (&blank, "null"),
                (&format!("row:{a}:live"), "0"),
            ],
        )
        .await?
        .expect_status(303);
    let current = read(&mut browser, &a).await?;
    assert_eq!(current["room"], Value::Null);
    assert_eq!(current["live"], false);
    assert_eq!(read(&mut browser, &b).await?["seats"], "12");
    assert_eq!(app.audit_key(Slot::NAME, key).await?.len(), 3);
    while jobs.deliver_one().await? {}
    assert_eq!(jobs.notifications().await?.len(), 3);
    Ok(())
}

#[test]
fn reject_duplicate_hidden_or_incomplete_edit_controls() -> Result<()> {
    let root = tempfile::tempdir()?;
    for invalid in [
        slots().admin(desk().read_only()),
        slots().admin(desk().list_edit(Slot::TITLE)),
        slots().admin(desk().list_edit(Slot::VERSION)),
        slots().admin(Admin::at(LIST).column(Slot::TITLE).list_edit(Slot::ROOM)),
        slots()
            .admin(desk())
            .with_schema(Schema::new().field(Slot::ROOM, FieldOptions::new().write_only())),
        slots().admin(desk()).with_schema(
            Schema::new().update_inputs(Form::new().field(Input::text("reason").required())),
        ),
        slots()
            .admin(Admin::at(LIST).list_edit(Slot::TITLE))
            .with_schema(Schema::new().field(Slot::ROOM, FieldOptions::new().required_on_update())),
    ] {
        assert!(matches!(
            App::new("Schedule")
                .accounts(Accounts::username())
                .mount(invalid)
                .project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}
