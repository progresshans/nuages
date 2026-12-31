use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name = "journal.Post", table = "dated_entry")]
#[schema(fields(id, title, series, edition, published, day))]
struct Post {
    id: Key<Self>,
    #[column(unique_for_date=published)]
    title: String,
    #[column(unique_for_month=day)]
    series: Option<String>,
    #[column(unique_for_year=published)]
    edition: i32,
    published: Option<UtcDateTime>,
    day: Date,
}
impl Policy for Post {
    const STAFF_PERMISSIONS: bool = true;
}

#[tokio::test]
async fn dates_ignore_time_and_month_numbers_cross_years_with_atomic_rejection() -> Result<()> {
    let app = App::new("Journal")
        .accounts(Accounts::username())
        .model::<Post>()
        .resource(
            Resource::<Post>::new()
                .name("journal.posts")
                .api("/posts/")
                .audit()
                .with_schema(
                    Schema::new().field(Post::TITLE, FieldOptions::new().alias("headline")),
                ),
        )
        .test()
        .await?;
    let mut editor = app.staff::<Post>("editor", &Permission::ALL).await?;
    let first = json!({"headline":"Front","series":"monthly","edition":1,"published":"2024-02-29T00:00:00Z","day":"2024-02-01"});
    editor
        .post_json("/posts/", first.clone())
        .await?
        .expect_status(201);
    let second = json!({"headline":"Front","series":"monthly","edition":2,"published":"2024-03-01T00:00:00Z","day":"2024-03-01"});
    editor
        .post_json("/posts/", second.clone())
        .await?
        .expect_status(201);
    for (key, value, code) in [
        (
            "published",
            json!("2024-02-29T23:59:59.999999Z"),
            "unique_for_date",
        ),
        ("day", json!("2023-02-02"), "unique_for_month"),
        ("edition", json!(1), "unique_for_year"),
    ] {
        let bad = editor
            .patch_json("/posts/2/", json!({(key):value}))
            .await?
            .expect_status(422);
        assert!(bad.text()?.contains(code), "{:?}", bad.text()?);
        if code == "unique_for_date" {
            assert!(bad.text()?.contains("headline"));
        }
    }
    let saved = editor.get("/posts/2/").await?.expect_status(200).json()?;
    assert_eq!(saved["edition"], 2);
    assert_eq!(saved["day"], "2024-03-01");
    assert_eq!(app.audit("journal.posts", 2).await?.len(), 1);
    editor
        .patch_json("/posts/2/", json!({"headline":"Front"}))
        .await?
        .expect_status(200);
    editor
        .post_json("/posts/", first.clone())
        .await?
        .expect_status(422);
    editor.post_json("/posts/",json!({"headline":"Front","edition":1,"published":null,"series":null,"day":"2024-02-01"})).await?.expect_status(201);
    assert_eq!(app.scope(Post::query().count()).await?, 3);
    // Service code may explicitly request model validation before committing.
    let duplicate = app
        .scope(atomic(async {
            let copy = Post::create([
                Post::TITLE.set("Front".into()),
                Post::EDITION.set(3),
                Post::DAY.set("2024-05-01".parse()?),
                Post::PUBLISHED.set(Some("2024-02-29T01:00:00Z".parse()?)),
            ])
            .await?;
            copy.validate_unique_periods().await
        }))
        .await;
    assert!(matches!(duplicate, Err(Error::Validation(_))));
    assert_eq!(app.scope(Post::query().count()).await?, 3);
    app.close().await?;
    Ok(())
}
