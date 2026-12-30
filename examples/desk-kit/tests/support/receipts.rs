//! Use the exact host installation, its existing staff member and an account
//! that can use the host but has no notice access. Both hosts start with draft 1.
use desk_kit::{ACKNOWLEDGMENTS, NOTICES, Notice};
use nuages::{
    Application, Client, Permission, Result, User,
    data::{Key, assert_queries},
};
use serde_json::json;

pub async fn exercise(
    app: &Application,
    publisher: &mut Client,
    denied: &mut Client,
) -> Result<()> {
    let published = publisher
        .post_json(
            "/api/notices/",
            json!({"title":"Action required","body":"Read this notice","published":true}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let id = published["id"].as_str().unwrap();
    let detail = format!("/api/notices/{id}/");
    let path = format!("{detail}acknowledge/");
    let first = || json!({"version":1});
    denied.post_json(&path, first()).await?.expect_status(403);
    publisher
        .post_json("/api/notices/1/acknowledge/", first())
        .await?
        .expect_status(404);
    publisher
        .post_json(&path, json!({"version":1,"reader_id":"1"}))
        .await?
        .expect_status(422);

    let viewer = app
        .test_staff::<Notice>("notice_reader", &[Permission::View])
        .await?;
    let auth = app.auth()?;
    // Count only the policy-filtered query. Login, authorization, opening
    // the snapshot and completing it can each perform independent work.
    let mut report = app.snapshot_for(Key::<User>::new(viewer.id())?).await?;
    // Include the original draft and this publication, not unrelated
    // notices installed by a particular host.
    let notices = report
        .resource::<Notice>(NOTICES)?
        .filter_expr(Notice::ID.is_in([Key::new(1)?, id.parse()?]));
    assert_eq!(
        assert_queries(1, desk_kit::counts(notices)).await?,
        (2, 1, 1)
    );
    report.commit().await?;
    let mut reader = viewer.login().await?;
    let saved = reader
        .post_json(&path, first())
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(saved["notice_id"], id);
    assert_eq!(saved["version"], 1);
    assert!(saved["acknowledged_at"].is_string());
    assert_eq!(saved.as_object().unwrap().len(), 3);
    assert_eq!(
        reader
            .post_json(&path, first())
            .await?
            .expect_status(200)
            .json()?,
        saved
    );
    let events = app.audit(ACKNOWLEDGMENTS, 1).await?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].actor_id, viewer.id().to_string());
    assert_eq!(events[0].action, "acknowledge");
    // Another reader creates a separate receipt instead of opening ours.
    publisher
        .post_json(&path, first())
        .await?
        .expect_status(201);
    assert_eq!(
        reader.get(&detail).await?.expect_status(200).json()?,
        published
    );
    assert_eq!(app.audit(NOTICES, id.parse().unwrap()).await?.len(), 1);
    reader
        .patch_json(&detail, json!({"body":"Changed","version":1}))
        .await?
        .expect_status(403);
    assert_eq!(publisher.get(&detail).await?.json()?, published);
    assert_eq!(app.audit(NOTICES, id.parse().unwrap()).await?.len(), 1);

    auth.set_model_permissions::<Notice>(viewer.id(), &[Permission::View, Permission::Change])
        .await?;
    let mut editor = viewer.login().await?;
    editor
        .patch_json(&detail, json!({"body":"Changed","version":1}))
        .await?
        .expect_status(200);
    editor.post_json(&path, first()).await?.expect_status(409);
    let newer = editor
        .post_json(&path, json!({"version":2}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(newer["version"], 2);
    auth.set_model_permissions::<Notice>(viewer.id(), &[])
        .await?;
    viewer
        .login()
        .await?
        .post_json(&path, json!({"version":2}))
        .await?
        .expect_status(403);
    Ok(())
}
