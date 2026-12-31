//! The ordinary page and API use the child policy without requiring a
//! standalone child route or the admin management grant.
use super::{BATCHES, Batch, LINES, Line, read};
use nuages::{Client, prelude::*};
use serde_json::{Value, json};

#[derive(Model)]
#[model(name = "packing.Label", table = "packing_label", audit = Required)]
#[schema(fields(id, batch(create_only), text, revision))]
struct Label {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    batch: UuidRef<Batch>,
    text: String,
    revision: Revision,
}

impl Policy for Label {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(actor: &Actor) -> bool {
        actor.is_staff()
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        actor.is_staff() && (self.text != "Frozen" || action == Action::Delete)
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, fields| {
        if row.text == "Private" {
            fields.hide(Self::BATCH);
            fields.hide(Self::TEXT);
        }
    });
}

async fn start(root: &std::path::Path, labels: ChildWrites) -> Result<(Application, Client)> {
    let parent = Resource::<Batch>::new()
        .api(BATCHES)
        .pages("/batches/")
        .children(
            "lines",
            Line::BATCH,
            Resource::new().api(LINES),
            ChildWrites::new().create().update().max_rows(2),
        )
        .children(
            "labels",
            Label::BATCH,
            Resource::<Label>::new().order_by(|l| l.text).page_size(1),
            labels,
        );
    let project = App::new("Packing")
        .accounts(Accounts::username())
        .mount(parent)
        // Observe committed rows through the policy. Direct ORM access to
        // audited resources is deliberately unavailable.
        .mount(
            Resource::<Label>::new()
                .name("packing.directory")
                .api("/directory/")
                .read_only(),
        )
        .project(root)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let user = app.test_user("operator").await?;
    app.auth()?.set_staff(user.id(), true).await?;
    let client = user.login().await?;
    Ok((app, client))
}

#[tokio::test]
async fn json_children_keep_their_positions_and_rollback_parent_rows_and_audits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (app, mut client) = start(root.path(), ChildWrites::new().create().delete()).await?;
    let paths = read(&mut client, "/openapi.json").await?["paths"].clone();
    let schema = |op: &Value| {
        jsonschema::draft202012::new(&op["requestBody"]["content"]["application/json"]["schema"])
            .unwrap()
    };
    let post = schema(&paths[BATCHES]["post"]);
    let patch = schema(&paths["/api/batches/{id}/"]["patch"]);
    let create = json!({"title":"Packing","lines":[{"title":"Box"},{"title":"Tape"}]});
    assert!(post.is_valid(&create));
    assert!(!post.is_valid(&json!({"title":"Packing","lines":[{"title":"Box","batch":"1"}]})));
    let mut invalid = create.clone();
    invalid["lines"][1] = json!({});
    assert!(!post.is_valid(&invalid));
    let failure = client
        .post_json(BATCHES, invalid)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(failure["errors"][0]["path"], json!(["lines", "1", "title"]));
    assert_eq!(read(&mut client, BATCHES).await?["items"], json!([]));
    assert_eq!(read(&mut client, LINES).await?["items"], json!([]));
    let mut excessive = create.clone();
    excessive["lines"]
        .as_array_mut()
        .unwrap()
        .push(json!({"title":"Seal"}));
    assert!(!post.is_valid(&excessive));
    client
        .post_json(BATCHES, excessive)
        .await?
        .expect_status(422);
    let data = client
        .post_json(BATCHES, create)
        .await?
        .expect_status(201)
        .json()?;
    assert!(data.get("lines").is_none());
    let id = data["id"].as_str().unwrap().parse::<UuidKey<Batch>>()?;
    let detail = format!("{BATCHES}{id}/");
    let lines = read(&mut client, LINES).await?;
    let first = &lines["items"][1]["id"];
    let second = &lines["items"][0]["id"];
    let mut change = json!({"version":1,"lines":[
        {"id":second,"version":1,"memo":"Keep dry"},
        {"id":first,"version":1,"title":"Parcel"}
    ]});
    assert!(patch.is_valid(&change));
    for (row, expected) in [
        (json!({"id":second,"version":1,"delete":true}), 403),
        (json!({"id":second,"version":1}), 422),
        (json!({"id":second,"title":"Stale"}), 422),
        (json!({"id":second,"version":2,"title":"Stale"}), 409),
    ] {
        let mut draft = change.clone();
        draft["lines"][0] = row;
        client
            .patch_json(&detail, draft)
            .await?
            .expect_status(expected);
    }
    let mut duplicate = change.clone();
    duplicate["lines"][1]["id"] = second.clone();
    let failure = client
        .patch_json(&detail, duplicate)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(failure["errors"][0]["path"], json!(["lines", "1", "id"]));
    let mut invalid = change.clone();
    invalid["lines"][0]["title"] = "".into();
    let failure = client
        .patch_json(&detail, invalid)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(failure["errors"][0]["path"], json!(["lines", "0", "title"]));
    assert_eq!(read(&mut client, &detail).await?, data);
    assert_eq!(read(&mut client, LINES).await?, lines);
    assert_eq!(app.audit_key(Batch::NAME, id).await?.len(), 1);
    let line = first.as_str().unwrap().parse::<i64>().unwrap();
    assert_eq!(app.audit(Line::NAME, line).await?.len(), 1);
    let saved = client
        .patch_json(&detail, change.clone())
        .await?
        .expect_status(200);
    assert_eq!(saved.json()?["version"], 2);
    let after = read(&mut client, LINES).await?;
    assert_eq!(after["items"][1]["title"], "Parcel");
    assert_eq!(after["items"][0]["memo"], "Keep dry");
    let log = app.audit(Line::NAME, line).await?;
    assert_eq!(log.len(), 2);
    assert!(
        log.iter()
            .any(|entry| Some(entry.request_id.as_str()) == saved.header("x-request-id"))
    );
    change["lines"][0]["version"] = 2.into();
    change["lines"][1]["version"] = 2.into();
    client.patch_json(&detail, change).await?.expect_status(409);
    assert_eq!(read(&mut client, LINES).await?, after);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn delete_only_controls_require_a_visible_parent_reference_and_declared_revision()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let (app, mut client) = start(root.path(), ChildWrites::new().create().delete()).await?;
    let parent = super::create(
        &mut client,
        BATCHES,
        json!({
            "title":"Dispatch","labels":[{"text":"External"},{"text":"Private"}]
        }),
    )
    .await?;
    let labels = read(&mut client, "/directory/").await?;
    let public = labels["items"][1]["id"].as_str().unwrap();
    let private = labels["items"][0]["id"].as_str().unwrap();
    let detail = format!("{BATCHES}{parent}/");
    let edit = format!("/batches/{parent}/edit/");
    let page = client.get(&edit).await?.expect_status(200);
    let html = page.text()?;
    // The hidden initial sort key must not consume the one visible slot.
    assert!(html.contains("inline.labels.0.delete"));
    assert!(!html.contains("inline.labels.0.text"));
    assert!(!html.contains("inline.labels.1.id"));
    assert!(!html.contains("Private"));
    // An unchecked delete box still submits the row's id and revision.
    // Both the row guard and expected version are checked under lock.
    for (row, version, status) in [(private, "1", 403), (public, "2", 409)] {
        client
            .post_form(
                &edit,
                &[
                    ("version", "1"),
                    ("title", "Attempt"),
                    ("inline.labels.0.id", row),
                    ("inline.labels.0.version", version),
                ],
            )
            .await?
            .expect_status(status);
    }
    assert_eq!(read(&mut client, &detail).await?["version"], 1);
    client
        .post_form(
            &edit,
            &[
                ("version", "1"),
                ("title", "Packed"),
                ("inline.labels.0.id", public),
                ("inline.labels.0.version", "1"),
            ],
        )
        .await?
        .expect_status(303);
    assert_eq!(read(&mut client, "/directory/").await?, labels);
    let delete = json!({"id":public,"revision":1,"delete":true});
    for (row, status) in [
        (json!({"id":private,"revision":1,"delete":true}), 403),
        (json!({"id":public,"revision":1,"text":"New"}), 403),
        (json!({"id":public,"revision":2,"delete":true}), 409),
        (json!({"id":public,"revision":1,"delete":false}), 422),
        (json!({"id":public,"delete":true}), 422),
    ] {
        client
            .patch_json(&detail, json!({"version":2,"labels":[row]}))
            .await?
            .expect_status(status);
    }
    let api = read(&mut client, "/openapi.json").await?;
    let schema = &api["paths"]["/api/batches/{id}/"]["patch"]["requestBody"]["content"]["application/json"]
        ["schema"];
    let patch = jsonschema::draft202012::new(schema).unwrap();
    let draft = json!({"version":2,"labels":[delete]});
    assert!(patch.is_valid(&draft));
    assert!(
        !patch.is_valid(&json!({"version":2,"labels":[{"id":public,"version":1,"delete":true}]}))
    );
    client.patch_json(&detail, draft).await?.expect_status(200);
    let remaining = read(&mut client, "/directory/").await?;
    assert_eq!(remaining["items"], json!([labels["items"][0]]));
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn an_unchecked_delete_only_row_does_not_require_edit_permission() -> Result<()> {
    let root = tempfile::tempdir()?;
    let writes = ChildWrites::new().create().update().delete();
    let (app, mut client) = start(root.path(), writes).await?;
    let parent = super::create(
        &mut client,
        BATCHES,
        json!({
            "title":"Moving","labels":[{"text":"Frozen"}]
        }),
    )
    .await?;
    let labels = read(&mut client, "/directory/").await?;
    let id = labels["items"][0]["id"].as_str().unwrap();
    let edit = format!("/batches/{parent}/edit/");
    let page = client.get(&edit).await?.expect_status(200);
    assert!(page.text()?.contains("inline.labels.0.delete"));
    assert!(!page.text()?.contains("inline.labels.0.text"));
    let mut fields = vec![
        ("version", "1"),
        ("title", "Moved"),
        ("inline.labels.0.id", id),
        ("inline.labels.0.version", "1"),
    ];
    fields.push(("inline.labels.0.text", "Attempt"));
    client.post_form(&edit, &fields).await?.expect_status(403);
    fields.pop();
    client.post_form(&edit, &fields).await?.expect_status(303);
    assert_eq!(read(&mut client, "/directory/").await?, labels);
    fields[0].1 = "2";
    fields.push(("inline.labels.0.delete", "on"));
    client.post_form(&edit, &fields).await?.expect_status(303);
    assert_eq!(read(&mut client, "/directory/").await?["items"], json!([]));
    app.close().await;
    Ok(())
}

#[test]
fn group_names_and_operations_cannot_shadow_the_parent_contract() -> Result<()> {
    let root = tempfile::tempdir()?;
    for (name, writes) in [
        ("title", ChildWrites::new().create()),
        ("lines", ChildWrites::new()),
        ("lines", ChildWrites::new().delete().extra(1)),
    ] {
        let parent = Resource::<Batch>::new().api(BATCHES).children(
            name,
            Line::BATCH,
            Resource::new(),
            writes,
        );
        assert!(matches!(
            App::new("Packing")
                .accounts(Accounts::username())
                .mount(parent)
                .project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}
