use super::branches::{AUTHORS, LOANS, attach};
use super::{Application, Client, Result, Value, json};

fn key(value: &Value) -> i64 {
    value["id"].as_str().unwrap().parse().unwrap()
}

fn return_url(receipt: &Value) -> String {
    format!("{LOANS}{}/return/", key(receipt))
}

async fn status(client: &mut Client) -> Result<Value> {
    client.get(LOANS).await?.expect_status(200).json()
}

pub(super) async fn fresh(staff: &mut Client) -> Result<()> {
    let spec = staff
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let paths = &spec["paths"];
    let authors = &paths["/api/books/{id}/authors/"];
    let page = &authors["get"]["responses"]["200"]["content"]["application/json"]["schema"];
    let credit = &authors["post"]["responses"]["201"]["content"]["application/json"]["schema"];
    let listed = &page["properties"]["items"]["items"];
    assert_eq!(listed["properties"], credit["properties"]);
    assert_eq!(listed["properties"].as_object().unwrap().len(), 3);
    for key in ["id", "author_id", "name"] {
        assert_eq!(credit["properties"][key]["type"], "string");
    }
    let loans = &paths["/api/books/{id}/loans/"]["post"];
    let receipt = &loans["responses"]["201"]["content"]["application/json"]["schema"];
    assert_eq!(receipt["properties"]["book_id"]["type"], "string");
    assert_eq!(receipt["properties"]["borrowed_at"]["format"], "date-time");
    assert!(receipt["properties"].get("reader").is_none());
    assert_eq!(
        loans["requestBody"]["content"]["application/json"]["schema"]["additionalProperties"],
        false
    );
    let first = attach(staff, AUTHORS, "R-1", 201).await?;
    assert_eq!(
        staff.get(AUTHORS).await?.expect_status(200).json()?["items"],
        json!([first])
    );
    let loan = staff
        .post_json(LOANS, json!({}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(status(staff).await?["loan"], loan);
    staff
        .post_json(&return_url(&loan), json!({}))
        .await?
        .expect_status(200);
    assert_eq!(status(staff).await?, json!({"available":true,"loan":null}));
    Ok(())
}

pub(super) async fn authors(
    app: &Application,
    staff: &mut Client,
    other: &mut Client,
    prior: &Value,
) -> Result<()> {
    let mut guest = app.client();
    guest.get(AUTHORS).await?.expect_status(401);
    guest.get(LOANS).await?.expect_status(401);
    let private = "/api/books/2/authors/";
    other.get(private).await?.expect_status(404);
    other
        .get("/api/books/999999/authors/")
        .await?
        .expect_status(404);
    other.get("/api/books/2/loans/").await?.expect_status(404);
    other
        .post_json(AUTHORS, json!({"code":"X","name":"Forged"}))
        .await?
        .expect_status(403);
    staff
        .post_json(AUTHORS, json!({"code":"X","name":"   "}))
        .await?
        .expect_status(422);

    // Same catalog code across books, and two distinct people with the same
    // display name. Retry must not allocate a credit or add another audit.
    assert_eq!(&attach(staff, AUTHORS, "　R-1 ", 200).await?, prior);
    assert_eq!(app.audit("library.Credit", key(prior)).await?.len(), 1);
    staff
        .post_json(AUTHORS, json!({"code":"R-1","name":"Someone else"}))
        .await?
        .expect_status(409);
    let shared = attach(staff, private, "R-1", 201).await?;
    assert_eq!(shared["author_id"], prior["author_id"]);
    let distinct = attach(staff, AUTHORS, "R-2", 201).await?;
    assert_ne!(distinct["author_id"], prior["author_id"]);
    assert_eq!(
        other.get(AUTHORS).await?.json()?["items"],
        json!([prior, distinct])
    );
    let wrong = format!("{AUTHORS}{}/", key(&shared));
    staff.delete(&wrong).await?.expect_status(404);
    let link = format!("{AUTHORS}{}/", key(&distinct));
    other.delete(&link).await?.expect_status(403);
    staff.delete(&link).await?.expect_status(204);
    staff.delete(&link).await?.expect_status(404);
    assert_eq!(app.audit("library.Credit", key(&distinct)).await?.len(), 2);
    assert_eq!(staff.get(private).await?.json()?["items"], json!([shared]));
    assert_eq!(other.get(AUTHORS).await?.json()?["items"], json!([prior]));
    #[cfg(feature = "html")]
    correct_byline(app, staff, other, prior).await?;
    Ok(())
}

#[cfg(feature = "html")]
async fn correct_byline(
    app: &Application,
    librarian: &mut Client,
    reader: &mut Client,
    credit: &Value,
) -> Result<()> {
    let base = "/admin/library/author/";
    let export = "/admin/library/author/pages/bylines/";
    let export_link = format!(r#"href="{export}""#);
    let offers_export = |html: &str| html.replace("&#x2f;", "/").contains(&export_link);
    let author: i64 = credit["author_id"].as_str().unwrap().parse().unwrap();
    let change = format!("{base}{author}/change/");
    // The library operation and the model-specific staff grants are independent.
    librarian.get(base).await?.expect_status(403);
    librarian.get(export).await?.expect_status(403);
    let account = app.test_user("byline_editor").await?;
    let auth = app.auth()?;
    auth.provision_staff(account.id(), "bylines", "library.Author.view")
        .await?;
    auth.set_permission("bylines", "library.Author.change", true)
        .await?;
    let mut editor = account.login().await?;
    editor.get("/api/books/2/").await?.expect_status(404);
    editor
        .get("/api/books/2/authors/")
        .await?
        .expect_status(404);
    editor.get(&format!("{base}add/")).await?.expect_status(403);
    let form = editor.get(&change).await?.expect_status(200);
    assert!(form.text()?.contains("Robin"));
    assert!(!form.text()?.contains("name=\"code\""));
    editor
        .post_form(&change, &[("code", "forged"), ("name", "Rejected")])
        .await?
        .expect_status(403);
    editor
        .post_form(&change, &[("name", " 　")])
        .await?
        .expect_status(422);
    assert_eq!(reader.get(AUTHORS).await?.json()?["items"], json!([credit]));
    assert!(app.audit("admin.library.Author", author).await?.is_empty());
    editor
        .post_form(&change, &[("name", "　Robin Jones  ")])
        .await?
        .expect_status(303);

    // The ordinary storage projection in the existing API reads the same row.
    let mut updated = credit.clone();
    updated["name"] = json!("Robin Jones");
    assert_eq!(
        reader.get(AUTHORS).await?.json()?["items"],
        json!([updated])
    );
    // Retrying the original connection compares the service input with the
    // editor's stored byline. A padded name must not create a false conflict.
    let replay = librarian
        .post_json(AUTHORS, json!({"code":"R-1","name":" Robin Jones　"}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(replay, updated);
    assert_eq!(app.audit("library.Credit", key(credit)).await?.len(), 1);
    let private = librarian.get("/api/books/2/authors/").await?.json()?;
    assert_eq!(private["items"][0]["name"], "Robin Jones");
    assert_eq!(private["items"][0]["author_id"], credit["author_id"]);
    let page = editor.get(base).await?.expect_status(200);
    assert!(offers_export(page.text()?));
    let data = editor.get(export).await?.expect_status(200).json()?;
    let rows = data["items"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|r| r["id"] == credit["author_id"] && r["name"] == "Robin Jones")
    );
    assert!(rows.iter().all(|r| r.get("code").is_none()));
    let service = app.audit("library.Author", author).await?;
    assert_eq!(service.len(), 1);
    assert_eq!(service[0].action, "create");
    let staff = app.audit("admin.library.Author", author).await?;
    assert_eq!(staff.len(), 1);
    assert_eq!(staff[0].action, "edit");
    assert_eq!(staff[0].fields, ["name"]);
    assert_eq!(staff[0].actor_id, account.public_id().to_string());
    let history = editor
        .get(&format!("{base}{author}/history/"))
        .await?
        .expect_status(200);
    assert!(history.text()?.contains("name"));

    auth.set_permission("bylines", "library.Author.change", false)
        .await?;
    let mut reader_only = account.login().await?;
    let page = reader_only.get(base).await?.expect_status(200);
    assert!(!offers_export(page.text()?));
    reader_only.get(export).await?.expect_status(403);
    reader_only
        .post_form(&change, &[("name", "Revoked")])
        .await?
        .expect_status(403);
    assert_eq!(app.audit("admin.library.Author", author).await?.len(), 1);
    Ok(())
}

pub(super) async fn loans(
    app: &Application,
    staff: &mut Client,
    mut reader: Client,
    mut other: Client,
) -> Result<()> {
    other
        .post_json("/api/books/2/loans/", json!({}))
        .await?
        .expect_status(404);
    // The owner can see their private copy, but lending requires it to be public.
    reader
        .post_json("/api/books/2/loans/", json!({}))
        .await?
        .expect_status(404);
    assert_eq!(
        reader
            .get("/api/books/2/loans/")
            .await?
            .expect_status(200)
            .json()?,
        json!({"available":false,"loan":null})
    );
    reader
        .post_json(LOANS, json!({"reader":"1"}))
        .await?
        .expect_status(422);
    assert_eq!(
        status(&mut reader).await?,
        json!({"available":true,"loan":null})
    );
    let (a, b) = tokio::join!(
        reader.post_json(LOANS, json!({})),
        other.post_json(LOANS, json!({}))
    );
    let (a, b) = (a?, b?);
    let (mut winner, mut contender, receipt) = match (a.status(), b.status()) {
        (201, 409) => (reader, other, a.json()?),
        (409, 201) => (other, reader, b.json()?),
        pair => panic!("expected one borrower and one conflict, got {pair:?}"),
    };
    assert_eq!(receipt["book_id"], "1");
    assert!(receipt["returned_at"].is_null() && receipt.get("reader").is_none());
    assert_eq!(status(&mut winner).await?["loan"], receipt);
    assert_eq!(
        status(&mut contender).await?,
        json!({"available":false,"loan":null})
    );
    assert_eq!(status(staff).await?["loan"], receipt);
    assert_eq!(
        winner
            .post_json(LOANS, json!({}))
            .await?
            .expect_status(200)
            .json()?,
        receipt
    );
    let path = return_url(&receipt);
    contender
        .post_json(&path, json!({}))
        .await?
        .expect_status(404);
    staff
        .post_json(&path.replace("/books/1/", "/books/2/"), json!({}))
        .await?
        .expect_status(404);
    let closed = winner
        .post_json(&path, json!({}))
        .await?
        .expect_status(200)
        .json()?;
    assert!(closed["returned_at"].is_string());
    let next = contender
        .post_json(LOANS, json!({}))
        .await?
        .expect_status(201)
        .json()?;
    assert_ne!(next["id"], receipt["id"]);
    assert_eq!(
        winner
            .post_json(&path, json!({}))
            .await?
            .expect_status(200)
            .json()?,
        closed
    );
    assert_eq!(status(&mut contender).await?["loan"], next);
    staff
        .post_json(&return_url(&next), json!({}))
        .await?
        .expect_status(200);
    for row in [receipt, next] {
        let events = app.audit("library.Loan", key(&row)).await?;
        assert_eq!(events.len(), 2);
        assert!(
            events
                .iter()
                .any(|e| e.action == "borrow" && e.version == Some(1))
        );
        assert!(
            events
                .iter()
                .any(|e| e.action == "return" && e.version == Some(2))
        );
    }
    assert_eq!(status(staff).await?, json!({"available":true,"loan":null}));
    staff
        .delete("/api/books/1/?version=2")
        .await?
        .expect_status(409);
    // Hide an already borrowed book. A previous receipt remains usable
    // for return even though book fields are no longer visible.
    let book = staff
        .post_json("/api/books/", json!({"title":"Limited", "is_public":true}))
        .await?
        .expect_status(201)
        .json()?;
    let detail = format!("/api/books/{}/", key(&book));
    let path = format!("{detail}loans/");
    let receipt = contender
        .post_json(&path, json!({}))
        .await?
        .expect_status(201)
        .json()?;
    staff
        .patch_json(&detail, json!({"version":1,"is_public":false}))
        .await?
        .expect_status(200);
    contender.get(&path).await?.expect_status(404);
    let back = format!("{path}{}/return/", key(&receipt));
    let result = contender
        .post_json(&back, json!({}))
        .await?
        .expect_status(200)
        .json()?;
    assert!(result["returned_at"].is_string() && result.get("title").is_none());
    Ok(())
}
