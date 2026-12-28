#[tokio::test]
async fn owners_can_edit_but_other_accounts_cannot_read_the_draft() -> nuages::Result<()> {
    let site = app().test().await?;
    let mut writer = site.user("writer").await?;
    let mut reader = site.user("reader").await?;

    let draft = writer
        .post_json(
            LIST,
            serde_json::json!({"title": "First", "content": "Private draft"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let detail = format!("{LIST}{}/", draft["id"].as_str().unwrap());
    reader.get(&detail).await?.expect_status(404);

    let edit = serde_json::json!({"version": draft["version"], "title": "Updated"});
    writer
        .patch_json(&detail, edit.clone())
        .await?
        .expect_status(200);
    writer.patch_json(&detail, edit).await?.expect_status(409);
    let saved = writer.get(&detail).await?.expect_status(200).json()?;
    assert_eq!(saved["title"], "Updated");
    assert_eq!(saved["content"], "Private draft");

    site.close().await
}
