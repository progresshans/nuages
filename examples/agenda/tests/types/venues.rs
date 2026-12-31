//! Exercise the same PostgreSQL-only model through a typed service,
//! generated controls and the staff editor.
use nuages::{Application, Client, Result};
use serde_json::json;

pub(super) async fn exercise(app: &Application, editor: &mut Client) -> Result<()> {
    let path = "/api/venues/";
    let data = json!({"name":"Studio", "amenities":["piano","screen","한글"],
        "open_days":["2028-02-01","2028-03-01"],"group_size":[2,6]});
    let created = editor
        .post_json(path, data.clone())
        .await?
        .expect_status(201)
        .json()?;
    for field in ["name", "amenities", "open_days", "group_size"] {
        assert_eq!(created[field], data[field]);
    }
    let mut invalid = data.clone();
    invalid["amenities"] = json!(["bad", null]);
    editor.post_json(path, invalid).await?.expect_status(422);
    invalid = data;
    invalid["group_size"] = json!([4, 2]);
    editor.post_json(path, invalid).await?.expect_status(422);
    for (day, people, amenity, count) in [
        ("2028-02-29", 2, "screen", 1),
        ("2028-02-01", 5, "piano", 1),
        ("2028-03-01", 5, "piano", 0),
        ("2028-02-29", 6, "screen", 0),
        ("2028-02-29", 2, "stage", 0),
    ] {
        let result = editor
            .get(&format!(
                "{path}available/?day={day}&people={people}&amenity={amenity}"
            ))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(result["items"].as_array().unwrap().len(), count);
    }
    let guest = app
        .client()
        .get("/api/venues/available/?day=2028-02-29&people=2&amenity=screen")
        .await?;
    assert!(!guest.text()?.contains("Studio"));
    #[cfg(feature = "html")]
    {
        let id = created["id"].as_str().unwrap();
        let form = format!("/admin/venues/{id}/change/");
        let page = editor.get(&form).await?.expect_status(200);
        assert!(page.text()?.contains("piano"));
        editor
            .post_form(
                &form,
                &[
                    ("version", "1"),
                    ("name", "Studio"),
                    ("amenities", r#"["projector"]"#),
                    ("open_days", r#"["2028-02-01",null]"#),
                    ("group_size", "[2,10]"),
                ],
            )
            .await?
            .expect_status(303);
        let updated = editor
            .get(&format!("{path}{id}/"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(updated["amenities"], json!(["projector"]));
        assert_eq!(updated["open_days"], json!(["2028-02-01", null]));
    }
    Ok(())
}
