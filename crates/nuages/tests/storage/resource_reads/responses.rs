//! Per-operation response schemas narrow output without granting writes.
use nuages::prelude::*;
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
