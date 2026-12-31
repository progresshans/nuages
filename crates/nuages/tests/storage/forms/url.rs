//! Bookmarks store a link as submitted. No check makes a network request.
use nuages::prelude::*;
use serde_json::json;

#[derive(ModelField)]
#[model_field(url, trim)]
struct Link(String);

#[derive(Model)]
#[model(name = "reading.Bookmark", table = "reading_bookmark")]
#[schema(fields(id, target, mirror))]
struct Bookmark {
    id: Key<Self>,
    target: Link,
    mirror: Option<Link>,
}

impl Policy for Bookmark {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
}

fn submit() -> Form {
    Form::new().field(Input::url("target").required())
}

#[test]
fn web_links_require_an_authority_and_preserve_international_spelling() -> Result<()> {
    let standalone = submit();
    let model = Form::new().field(Input::for_create(Bookmark::TARGET));
    for link in [
        "http://localhost:8080",
        "https://[::1]:443/a%20b",
        "HTTPS://예시.한국/문서?제목=한글#참조",
        "https://example.test/@reader?q=a@b&next=%2Fhome",
    ] {
        let body = json!({"target":link}).to_string();
        for form in [&standalone, &model] {
            assert_eq!(form.json(body.as_bytes())?.text("target")?, link);
        }
    }
    for link in [
        "/notes",
        "//example.test",
        "ftp://example.test",
        "https:example.test",
        "http:/example.test",
        "http:///example.test",
        "https://?no-host",
        "https://.",
        "https://bad..host",
        "https://example.test:",
        "https://example.test:65536",
        "https://[abcd",
        "https://writer:pass@example.test/",
        "https://@example.test",
        "https://example.test\\other",
        "https://example.test/a b",
        "https://example.test/bad%zz",
        "https://exam\tple.test",
        "https://example.test/\n",
        "https://example.test/\u{85}",
        "https://exam\u{200b}ple.test",
        "https://example.test/\u{202e}a",
    ] {
        let body = json!({"target":link}).to_string();
        for form in [&standalone, &model] {
            assert!(
                matches!(form.json(body.as_bytes()), Err(Error::Validation(_))),
                "{link:?}"
            );
        }
    }
    let padded = b"target=+https%3A%2F%2FExample.test%2F+";
    assert_eq!(
        model.encoded(padded)?.text("target")?,
        "https://Example.test/"
    );
    assert!(standalone.encoded(padded).is_err());
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn bookmarks_share_url_validation_across_routes_admin_and_storage() -> Result<()> {
    let form = FormView::new(
        "reading.check",
        submit(),
        || json!({"type":"object","properties":{"valid":{"type":"boolean"}}}),
        |ctx, _| async move { ctx.json(json!({"valid":true})) },
    )
    .page("/check/", "Check link")
    .api("/api/check/");
    let site = App::new("Reading")
        .accounts(Accounts::username())
        .resource(Resource::<Bookmark>::new().api("/bookmarks/"))
        .form(form);
    #[cfg(feature = "html")]
    let site = site.admin(|admin| {
        admin.register::<Bookmark>();
    });
    #[cfg(not(feature = "html"))]
    let site = site.api_only();
    let app = site.test().await?;
    #[cfg(feature = "html")]
    let mut client = app.staff::<Bookmark>("editor", &Permission::ALL).await?;
    #[cfg(not(feature = "html"))]
    let mut client = app.test_user("editor").await?.login().await?;

    let spec = client
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let create = &spec["paths"]["/bookmarks/"]["post"];
    let output = &create["responses"]["201"]["content"]["application/json"]["schema"]["properties"];
    let input = &create["requestBody"]["content"]["application/json"]["schema"]["properties"];
    let check = &spec["paths"]["/api/check/"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"]["properties"];
    assert_eq!(output["target"]["format"], "iri");
    assert_eq!(input["target"]["else"]["format"], "iri");
    assert_eq!(check["target"]["format"], "iri");
    assert!(check["target"]["pattern"].is_string());
    assert_eq!(check["target"]["pattern"], output["target"]["pattern"]);

    for path in ["/api/check/", "/bookmarks/"] {
        let error = client
            .post_json(path, json!({"target":"https://@example.test/"}))
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(error["errors"][0]["code"], "invalid_url");
        assert_eq!(error["errors"][0]["path"], json!(["target"]));
    }
    let target = "https://예시.한국/뉴스";
    client
        .post_json("/api/check/", json!({"target":target}))
        .await?
        .expect_status(200);
    let data = json!({"target":target, "mirror":"http://example.test/backup"});
    let saved = client
        .post_json("/bookmarks/", data)
        .await?
        .expect_status(201)
        .json()?;
    let id: Key<Bookmark> = saved["id"].as_str().unwrap().parse()?;
    assert_eq!(saved["target"], target);
    let kept = client
        .patch_json(&format!("/bookmarks/{id}/"), json!({"target":target}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(kept["mirror"], "http://example.test/backup");
    assert!(
        app.scope(Bookmark::update(
            id,
            None,
            [Bookmark::TARGET.set(Link("//no-scheme".into()))]
        ))
        .await
        .is_err()
    );
    assert_eq!(app.scope(Bookmark::get(id)).await?.target.0, target);

    #[cfg(feature = "html")]
    {
        let browser = client.get("/check/").await?.expect_status(200);
        assert!(browser.text()?.contains(r#"type="url""#));
        let path = format!("/admin/reading/bookmark/{id}/change/");
        let edit = client.get(&path).await?.expect_status(200);
        assert_eq!(edit.text()?.matches(r#"type="url""#).count(), 2);
        assert!(!edit.text()?.contains("mirror:blank"));
        client
            .post_form(&path, &[("target", "https:///bad"), ("mirror", "")])
            .await?
            .expect_status(422);
        assert!(app.scope(Bookmark::get(id)).await?.mirror.is_some());
        client
            .post_form(&path, &[("target", target), ("mirror", "")])
            .await?
            .expect_status(303);
        assert!(app.scope(Bookmark::get(id)).await?.mirror.is_none());
    }
    app.close().await
}
