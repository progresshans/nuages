use super::*;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Node {
    #[serde(rename(deserialize = "children", serialize = "branches"))]
    children: Vec<Node>,
}

fn tree(name: &str, path: &str) -> Route {
    Route::post(
        name,
        path,
        dto::request::<Node>,
        dto::response::<Node>,
        |mut ctx| async move {
            let node: Node = ctx.input()?;
            ctx.json(node)
        },
    )
    .created()
}

fn resolve<'a>(api: &'a Value, reference: &Value) -> &'a Value {
    let fragment = reference.as_str().unwrap().strip_prefix('#').unwrap();
    let pointer = percent_encoding::percent_decode_str(fragment)
        .decode_utf8()
        .unwrap();
    api.pointer(&pointer)
        .expect("local OpenAPI pointer must resolve")
}

fn check(api: &Value, root: &Value, field: &str) {
    let reference = &root["properties"][field]["items"]["$ref"];
    assert!(std::ptr::eq(resolve(api, reference), root), "{reference}");
}

#[tokio::test]
async fn recursive_references_resolve_at_each_body_and_validate_locally() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = App::new("Trees")
        .accounts(Accounts::username())
        .route(tree("create_tree", "/trees/"))
        .route(tree("copy_tree", "/trees/{id}/copy/"))
        .route(Route::accept_typed(
            "import_tree",
            "/import/",
            |_, node: Node| async move { Ok(dto::Acceptance::Accepted(node)) },
        ))
        .project(dir.path())?;
    let api = project.describe();
    for (path, initial) in [
        ("/trees/", "201"),
        ("/trees/{id}/copy/", "201"),
        ("/import/", "202"),
    ] {
        let operation = &api["paths"][path]["post"];
        let input = &operation["requestBody"]["content"]["application/json"]["schema"];
        check(&api, input, "children");
        for status in ["200", initial] {
            let output = &operation["responses"][status]["content"]["application/json"]["schema"];
            check(&api, output, "branches");
        }
    }

    // Keep the actual validator anchored to the standalone request.
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.test_user("tree-reader").await?.login().await?;
    let body = json!({"children":[{"children":[]}]});
    let queued = client
        .post_json("/import/", body.clone())
        .await?
        .expect_status(202);
    let response = client.post_json("/trees/", body).await?.expect_status(200);
    assert_eq!(queued.json()?, response.json()?);
    assert_eq!(response.json()?, json!({"branches":[{"branches":[]}]}));
    client
        .post_json("/trees/", json!({"children":[{"branches":[]}]}))
        .await?
        .expect_status(422);
    app.close().await;
    Ok(())
}

#[test]
fn local_definitions_preserve_escaped_names_scopes_and_literal_data() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let schema = || {
        json!({
            "type":"object",
            "$defs":{"a/b~":{"type":"string"}},
            "properties":{
                "$ref":{"$ref":"#/$defs/a~1b~0"},
                "label":{"type":"object","examples":[{"$ref":"#"}],"default":{"$ref":"#"}},
                "nested":{"$id":"https://example.test/nested","properties":{"next":{"$ref":"#"}}}
            }
        })
    };
    let project = App::new("Shapes")
        .route(
            Route::get("manual", "/manual/", schema, |ctx| async move {
                ctx.json(json!({}))
            })
            .public(),
        )
        .project(dir.path())?;
    let api = project.describe();
    let root = &api["paths"]["/manual/"]["get"]["responses"]["200"]["content"]["application/json"]
        ["schema"];
    let reference = &root["properties"]["$ref"]["$ref"];
    assert!(std::ptr::eq(
        resolve(&api, reference),
        &root["$defs"]["a/b~"]
    ));
    for name in ["label", "nested"] {
        assert_eq!(root["properties"][name], schema()["properties"][name]);
    }
    Ok(())
}

#[cfg(feature = "images")]
#[test]
fn multipart_data_has_its_own_reference_root() -> Result<()> {
    #[derive(Model)]
    #[model(name = "media.Owner", table = "media_owner")]
    struct Owner {
        id: Key<Self>,
        title: String,
    }
    let dir = tempfile::tempdir()?;
    let project = App::new("Trees")
        .accounts(Accounts::username())
        .model::<Owner>()
        .command_images::<Owner>(ImageOptions::default())
        .route(tree("picture_tree", "/trees/{id}/image/").with_image())
        .project(dir.path())?;
    let api = project.describe();
    let input = &api["paths"]["/trees/{id}/image/"]["post"]["requestBody"]["content"]["multipart/form-data"]
        ["schema"]["properties"]["data"];
    check(&api, input, "children");
    Ok(())
}
