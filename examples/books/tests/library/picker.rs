//! The response uses an object, the edit form uses one scoped key.
use nuages::{Client, Result};
use serde_json::Value;

pub(super) async fn check(
    visitor: &mut Client,
    reader: &mut Client,
    staff: &mut Client,
    own: &Value,
    hidden: &str,
) -> Result<()> {
    visitor
        .get("/books/new/?pick=press_id")
        .await?
        .expect_status(401);
    reader
        .get("/admin/books/1/change/?pick=press_id")
        .await?
        .expect_status(403);
    let id = own["id"].as_str().unwrap();
    let current = own["press"]["id"].as_str().unwrap();
    let api = format!("/api/books/{id}/");
    let edit = format!("/books/{id}/edit/");
    let form = reader
        .get("/books/new/?pick=press_id&q=Press&lang=en")
        .await?
        .expect_status(200);
    let html = form.text()?.replace("&#x2f;", "/").replace("&amp;", "&");
    assert!(html.contains("<select") && html.contains(r#"name="press_id""#));
    assert!(html.contains(r#"name="press_id:q""#) && html.contains("Find an option"));
    assert!(html.contains("/books/new/?pick=press_id&page=1#field-press_id"));
    assert!(html.contains("Press") && !html.contains("비공개 출판사"));
    reader
        .get("/books/new/?pick=press")
        .await?
        .expect_status(403);
    let form = reader.get(&edit).await?.expect_status(200);
    assert!(
        form.text()?
            .contains(&format!("value=\"{current}\" selected"))
    );
    assert!(!form.text()?.contains("비공개 출판사"));

    // Searching with a draft neither saves fields nor loses the authorized
    // current selection when the search page itself has no matches.
    let draft = reader
        .post_form(
            &format!("{edit}?pick=press_id&page=1"),
            &[
                ("version", "1"),
                ("title", "Draft <title>"),
                ("press_id", current),
                ("press_id:q", "missing publisher"),
            ],
        )
        .await?
        .expect_status(200);
    let html = draft.text()?;
    assert!(html.contains("Draft &lt;title&gt;") && html.contains("Find an option"));
    assert!(html.contains(&format!("value=\"{current}\" selected")));
    assert_eq!(reader.get(&api).await?.json()?, *own);
    let denied = reader
        .post_form(
            &edit,
            &[("version", "1"), ("title", "Forged"), ("press_id", hidden)],
        )
        .await?
        .expect_status(422);
    assert!(!denied.text()?.contains("비공개 출판사"));
    assert!(
        !denied
            .text()?
            .contains(&format!("value=\"{hidden}\" selected"))
    );
    assert_eq!(reader.get(&api).await?.json()?, *own);

    for (version, selection) in [("1", ""), ("2", current), ("3", "keep")] {
        reader
            .post_form(
                &edit,
                &[
                    ("title", "Allowed"),
                    ("version", version),
                    ("press_id", selection),
                ],
            )
            .await?
            .expect_status(303);
        let book = reader.get(&api).await?.expect_status(200).json()?;
        assert!(book.get("press_id").is_none());
        if selection.is_empty() {
            assert!(book["press"].is_null());
        } else {
            assert_eq!(book["press"], own["press"]);
        }
    }

    let page = staff
        .get("/admin/books/1/change/?pick=press_id&q=Press&lang=ko")
        .await?
        .expect_status(200);
    let html = page.text()?.replace("&#x2f;", "/").replace("&amp;", "&");
    assert!(html.contains("선택할 항목 검색"));
    assert!(html.contains("/admin/books/1/change/?pick=press_id&page=1#field-press_id"));
    assert!(html.contains(&format!("value=\"{current}\" selected")));
    let add = staff.get("/admin/books/add/").await?.expect_status(200);
    assert!(add.text()?.contains("비공개 출판사"));
    Ok(())
}
