//! Assign existing events by key while showing only a title in the response.
use super::*;

#[derive(Model)]
#[model(name = "choice.Enrollment", table = "choice_enrollment", scope = office)]
#[schema(fields(id, event, backup, version))]
pub(super) struct Enrollment {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    office: Ref<Office>,
    #[column(on_delete = Restrict)]
    event: UuidRef<Event>,
    #[column(on_delete = Restrict)]
    backup: Option<UuidRef<Event>>,
    version: Revision,
}

impl Policy for Enrollment {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(actor: &Actor) -> bool {
        manager(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        manager(actor) && action == Action::Edit
    }
}

pub(super) fn resource() -> Resource<Enrollment> {
    let card = || {
        Resource::<Event>::new()
            .read_as::<NoKey>()
            .narrow(|_| Event::LISTED.eq(true))
    };
    enrollments()
        .nested(Enrollment::EVENT, card())
        .nested(Enrollment::BACKUP, card())
}

fn enrollments() -> Resource<Enrollment> {
    Resource::<Enrollment>::new()
        .membership(Enrollment::OFFICE, Member::ACCOUNT, Member::ACTIVE, role)
        .api("/api/{org}/enrollments/")
        .pages("/enrollments/{org}/")
        .with_schema(
            Schema::new()
                .field(Enrollment::EVENT, FieldOptions::new().alias("session"))
                .field(
                    Enrollment::BACKUP,
                    FieldOptions::new().relation_key("second_choice"),
                ),
        )
}

#[tokio::test]
async fn shared_picker_keeps_independent_keys_and_rechecks_eligibility() -> Result<()> {
    let events = Resource::<Event>::new()
        .membership(Event::OFFICE, Member::ACCOUNT, Member::ACTIVE, role)
        .api("/api/{org}/events/");
    let picker = choices().picker(Event::TITLE);
    let enrollments = enrollments()
        .nested(Enrollment::EVENT, picker.clone())
        .nested(Enrollment::BACKUP, picker);
    let site = App::new("Office")
        .accounts(Accounts::username())
        .mount(events)
        .mount(enrollments)
        .test()
        .await?;
    let host = site.test_user("host").await?;
    let (org, _) = office(&site, Key::new(host.id())?, "A").await?;
    let mut c = host.login().await?;
    let first = event(&mut c, org, "Alpha", true).await?;
    let second = event(&mut c, org, "Beta", true).await?;
    let form = c
        .get(&format!(
            "/enrollments/{org}/new/?pick=second_choice&q=Beta"
        ))
        .await?
        .expect_status(200);
    let html = form.text()?;
    assert!(html.contains(r#"name="event_id:q""#) && html.contains(&first));
    assert!(html.contains(r#"name="second_choice:q""#) && html.contains(&second));

    let path = format!("/api/{org}/enrollments/");
    let input = json!({"event_id":first, "second_choice":second});
    let created = c
        .post_json(&path, input.clone())
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(created["session"], json!({"id":first, "title":"Alpha"}));
    assert_eq!(created["backup"], json!({"id":second, "title":"Beta"}));
    c.patch_json(
        &format!("/api/{org}/events/{second}/"),
        json!({"listed":false, "version":1}),
    )
    .await?
    .expect_status(200);
    let denied = c.post_json(&path, input).await?.expect_status(422).json()?;
    assert_eq!(denied["errors"][0]["path"], json!(["second_choice"]));
    let rows = c.get(&path).await?.expect_status(200).json()?;
    assert_eq!(rows["items"].as_array().unwrap().len(), 1);
    assert_eq!(rows["items"][0]["session"], created["session"]);
    assert_eq!(rows["items"][0]["backup"], Value::Null);
    site.close().await
}

pub(super) async fn exercise(
    c: &mut Client,
    office: Key<Office>,
    first: &str,
    second: &str,
    denied: [&str; 6],
) -> Result<String> {
    let path = format!("/api/{office}/enrollments/");
    let spec = c.get("/openapi.json").await?.expect_status(200).json()?;
    let create = &spec["paths"]["/api/{org}/enrollments/"]["post"];
    let input = &create["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(input["required"], json!(["event_id"]));
    assert_eq!(input["properties"]["event_id"]["format"], "uuid");
    assert_eq!(input["properties"]["second_choice"]["writeOnly"], true);
    assert!(input["properties"].get("session").is_none());
    let out = &create["responses"]["201"]["content"]["application/json"]["schema"]["properties"];
    assert_eq!(out["session"]["properties"]["title"]["type"], "string");
    assert!(out["session"]["properties"].get("id").is_none() && out.get("event_id").is_none());

    for bad in denied {
        let response = c
            .post_json(&path, json!({"event_id":bad}))
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(response["errors"][0]["path"], json!(["event_id"]));
        assert_eq!(response["errors"][0]["code"], "invalid_value");
    }
    c.post_json(&path, json!({})).await?.expect_status(422);
    c.post_json(&path, json!({"event_id":{"id":first}}))
        .await?
        .expect_status(422);
    c.post_json(&path, json!({"session":first}))
        .await?
        .expect_status(403);
    let created = c
        .post_json(&path, json!({"event_id":first,"second_choice":second}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(created["session"], json!({"title":"Alpha <hall>"}));
    assert_eq!(created["backup"], json!({"title":"Bravo"}));
    assert!(!created.to_string().contains(first) && !created.to_string().contains(second));
    let id = created["id"].as_str().unwrap();
    let detail = format!("{path}{id}/");
    c.patch_json(
        &detail,
        json!({"version":1,"event_id":second,"second_choice":denied[0]}),
    )
    .await?
    .expect_status(422);
    assert_eq!(c.get(&detail).await?.json()?, created);
    let changed = c
        .patch_json(
            &detail,
            json!({"version":1,"event_id":second,"second_choice":null}),
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(changed["session"], created["backup"]);
    assert_eq!(changed.get("backup"), Some(&Value::Null));
    Ok(id.to_owned())
}

pub(super) async fn revoked(
    c: &mut Client,
    office: Key<Office>,
    id: &str,
    key: &str,
) -> Result<()> {
    let path = format!("/api/{office}/enrollments/{id}/");
    let item = c.get(&path).await?.expect_status(200).json()?;
    assert_eq!(item.get("session"), Some(&Value::Null));
    let edit = format!("/enrollments/{office}/{id}/edit/");
    let response = c.get(&edit).await?.expect_status(200);
    assert!(response.text()?.contains("name=\"event_id\""));
    assert!(!response.text()?.contains(key));
    submit(c, &edit, &[("version", "2"), ("event_id", key)], 422).await?;
    assert_eq!(c.get(&path).await?.json()?, item);
    Ok(())
}
