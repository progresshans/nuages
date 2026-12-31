//! Per-operation response schemas narrow output without granting writes.
use nuages::{data::measure_queries, prelude::*};
use serde_json::json;

#[derive(Model)]
#[model(name = "press.Story", table = "response_story")]
#[schema(fields(id, title, body, reviewed, version))]
struct Story {
    id: Key<Self>,
    title: String,
    body: String,
    #[column(default = false)]
    reviewed: bool,
    version: Revision,
}

impl Policy for Story {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(user: Option<&Actor>) -> FieldAccess<Self> {
        let mut visible = FieldAccess::schema();
        if user.is_none() {
            visible.hide(Self::BODY);
        }
        visible
    }
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        matches!(action, Action::Edit)
    }
}

schema!(Card for Story, fields(id,title), read_only);
schema!(Detail for Story, fields(id,title,body,version), read_only);
schema!(Created for Story, fields(id,version), read_only);
schema!(Updated for Story, fields(id,title,version), read_only);
schema!(MissingKey for Story, fields(title), read_only);

fn stories() -> Resource<Story> {
    Resource::new()
        .name("press.stories")
        .api("/stories/")
        .with_schema(Schema::new().field(Story::TITLE, FieldOptions::new().alias("headline")))
}

#[tokio::test]
async fn shared_route_keeps_input_and_output_independent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = App::new("Publisher")
        .accounts(Accounts::username())
        .resource(
            stories()
                .list_as::<Card>()
                .detail_as::<Detail>()
                .create_as::<Created>()
                .update_as::<Updated>(),
        )
        .resource(
            Resource::<Story>::new()
                .name("press.fallback")
                .api("/drafts/")
                .detail_as::<Detail>(),
        )
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.test_user("writer").await?.login().await?;
    let created = client
        .post_json(
            "/stories/",
            json!({
                "headline":"A", "body":"first", "reviewed":true
            }),
        )
        .await?
        .expect_status(201)
        .json()?;
    let id = created["id"].as_str().unwrap();
    assert_eq!(created, json!({"id":id,"version":1}));
    let path = format!("/stories/{id}/");
    let edited = client
        .patch_json(&path, json!({"body":"second","version":1}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(edited, json!({"id":id,"version":2,"headline":"A"}));
    client
        .patch_json(&path, json!({"body":"stale","version":1}))
        .await?
        .expect_status(409);
    let list = client.get("/stories/").await?.json()?;
    assert_eq!(list["items"], json!([{"id":id,"headline":"A"}]));
    let item = client.get(&path).await?.json()?;
    assert_eq!(
        item,
        json!({"id":id,"headline":"A","body":"second","version":2})
    );
    let public = app.client().get(&path).await?.json()?;
    assert_eq!(public, json!({"id":id,"headline":"A","version":2}));
    let other = client
        .post_json("/drafts/", json!({"title":"Fallback","body":"kept"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(other["body"], "kept");
    assert!(other.get("reviewed").is_none());
    let spec = client.get("/openapi.json").await?.json()?;
    let base = &spec["paths"]["/stories/"];
    let record = &spec["paths"]["/stories/{id}/"];
    let select = |op: &serde_json::Value, code: &str| {
        op["responses"][code]["content"]["application/json"]["schema"]["properties"].clone()
    };
    let list = select(&base["get"], "200");
    let card = &list["items"]["items"]["properties"];
    assert_eq!(card.as_object().unwrap().len(), 2);
    assert!(card.get("headline").is_some() && card.get("title").is_none());
    assert_eq!(select(&base["post"], "201").as_object().unwrap().len(), 2);
    assert!(select(&record["patch"], "200").get("body").is_none());
    assert!(select(&record["get"], "200").get("body").is_some());
    for op in [&base["post"], &record["patch"]] {
        let props = &op["requestBody"]["content"]["application/json"]["schema"]["properties"];
        assert!(props.get("body").is_some() && props.get("headline").is_some());
    }
    app.close().await;
    Ok(())
}

#[test]
fn a_response_cannot_widen_the_resource_or_reenable_writes() -> Result<()> {
    let root = tempfile::tempdir()?;
    for invalid in [
        stories().list_as::<MissingKey>(),
        stories().read_as::<Card>().detail_as::<Detail>(),
        stories().update_as::<Updated>().read_only(),
        Resource::<Story>::new()
            .pages("/stories/")
            .list_as::<Card>(),
    ] {
        assert!(matches!(
            App::new("Invalid")
                .accounts(Accounts::username())
                .mount(invalid)
                .project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[derive(Model)]
#[model(name = "press.Issue", table = "response_issue")]
#[schema(fields(id, title, lead, backup, version))]
struct Issue {
    id: Key<Self>,
    title: String,
    #[column(on_delete = Restrict)]
    lead: Ref<Story>,
    #[column(on_delete = Restrict)]
    backup: Ref<Story>,
    version: Revision,
}

impl Policy for Issue {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    const FIELD_MASKS: &'static [FieldMask<Self>] =
        &[Self::TITLE.hide_if(|row, _| row.title == "Private")];
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
}

schema!(Receipt for Issue, fields(id,version), read_only);
schema!(Cover for Issue, fields(id,lead), read_only);
schema!(Reserve for Issue, fields(id,backup), read_only);

fn issues() -> Resource<Issue> {
    let approved = || {
        Resource::<Story>::new()
            .read_as::<Card>()
            .narrow(|_| Story::REVIEWED.eq(true))
    };
    Resource::new()
        .search(Issue::TITLE)
        .nested_with_picker(Issue::LEAD, approved(), Story::TITLE)
        .relation(Issue::BACKUP, approved(), Story::TITLE)
}

#[tokio::test]
async fn mixed_relations_load_only_requested_outputs_without_skipping_input_checks() -> Result<()> {
    let app = App::new("Publisher")
        .accounts(Accounts::username())
        .mount(stories())
        .mount(issues().name("press.all").api("/all/"))
        .mount(
            issues()
                .api("/issues/")
                .list_as::<Receipt>()
                .detail_as::<Cover>()
                .create_as::<Receipt>()
                .update_as::<Reserve>(),
        )
        .test()
        .await?;
    let mut editor = app.test_user("writer").await?.login().await?;
    let story = editor
        .post_json(
            "/stories/",
            json!({"headline":"News", "body":"text", "reviewed":true}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let key = story["id"].as_str().unwrap();
    let input = json!({"title":"Spring","lead_id":key,"backup":key});
    // Compare identical authenticated writes. Both still validate both
    // selectors under lock; only the complete response reads them again.
    let (created, narrow) = measure_queries(editor.post_json("/issues/", input.clone())).await;
    let created = created?.expect_status(201).json()?;
    let id = created["id"].as_str().unwrap();
    assert_eq!(created, json!({"id":id,"version":1}));
    let (other, full) = measure_queries(editor.post_json("/all/", input)).await;
    let other = other?.expect_status(201).json()?;
    assert_eq!(other["lead"], json!({"id":key,"title":"News"}));
    assert_eq!(other["backup"], key);
    assert_eq!(full.fetches, narrow.fetches + 2);

    let mut public = app.client();
    // The title participates in per-row search admission but isn't in Receipt.
    let (page, counts) = measure_queries(public.get("/issues/?q=Spring")).await;
    assert_eq!((counts.fetches, counts.rows_returned), (1, 2));
    assert_eq!(
        page?.expect_status(200).json()?["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let path = format!("/issues/{id}/");
    let (detail, counts) = measure_queries(public.get(&path)).await;
    assert_eq!(
        detail?.expect_status(200).json()?,
        json!({"id":id,"lead":other["lead"]})
    );
    assert_eq!((counts.fetches, counts.rows_returned), (2, 2));

    let change = json!({"title":"Private","version":1});
    let (edited, narrow) = measure_queries(editor.patch_json(&path, change.clone())).await;
    assert_eq!(
        edited?.expect_status(200).json()?,
        json!({"id":id,"backup":key})
    );
    let other_path = format!("/all/{}/", other["id"].as_str().unwrap());
    let (edited, full) = measure_queries(editor.patch_json(&other_path, change)).await;
    edited?.expect_status(200);
    assert_eq!(full.fetches, narrow.fetches + 1);
    let page = public
        .get("/issues/?q=Private")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(page["items"], json!([]));

    // Narrowing the response never grants access to hidden targets.
    editor
        .patch_json(
            &format!("/stories/{key}/"),
            json!({"reviewed":false,"version":1}),
        )
        .await?
        .expect_status(200);
    let detail = public.get(&path).await?.expect_status(200).json()?;
    assert_eq!(detail, json!({"id":id,"lead":null}));
    let denied = editor
        .patch_json(&path, json!({"lead_id":key, "version":2}))
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(denied["errors"][0]["path"], json!(["lead_id"]));
    app.close().await
}
