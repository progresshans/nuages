use super::*;

fn queue() -> Resource<Request> {
    Resource::new()
        .name("clinic.inbox")
        .api("/api/requests/")
        .action(ACCEPT, "accept", |_| Ok(vec![Request::ACCEPTED.set(true)]))
        .action(REOPEN, "reopen", |_| Ok(vec![Request::ACCEPTED.set(false)]))
        .notify(ACCEPT)
        .notify(REOPEN)
        .admin(
            Admin::at("/office/")
                .action_label_for(REOPEN, "Review again")
                .action(ACCEPT)
                .atomic_bulk_action(ACCEPT)
                .action_label("Old wording")
                .action(REOPEN)
                .bulk_action(REOPEN)
                .action_label_for(ACCEPT, "Admit"),
        )
}

#[test]
fn actions_need_distinct_routes_and_unambiguous_batch_modes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for invalid in [
        queue().action(Action::named("third"), "accept", |_| Ok(vec![])),
        queue().action(REOPEN, "second", |_| Ok(vec![])),
        queue().notify(Action::named("other")),
        queue().admin(
            Admin::at("/staff/")
                .action(ACCEPT)
                .action_label_for(REOPEN, "Unknown"),
        ),
        queue().admin(
            Admin::at("/staff/")
                .action(ACCEPT)
                .action_label_for(ACCEPT, " "),
        ),
        queue().admin(
            Admin::at("/staff/")
                .action(ACCEPT)
                .action_label_for(ACCEPT, "One")
                .action_label_for(ACCEPT, "Two"),
        ),
        queue().admin(
            Admin::at("/staff/")
                .bulk_action(REOPEN)
                .atomic_bulk_action(REOPEN),
        ),
    ] {
        assert!(matches!(
            App::new("Clinic")
                .accounts(Accounts::username())
                .mount(invalid)
                .project(dir.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn selection_failure_rolls_back_data_history_and_notifications_only_for_atomic_actions()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = start(dir.path(), App::new("Clinic").connections(1).mount(queue())).await?;
    let mut editor = sign_in(&app, "dispatch", true).await?;
    let mut viewer = sign_in(&app, "observer", false).await?;
    for title in ["A", "B"] {
        editor
            .post_json("/api/requests/", json!({"title":title}))
            .await?
            .expect_status(201);
    }
    let html = editor
        .get("/office/")
        .await?
        .expect_status(200)
        .text()?
        .replace("&#x2f;", "/");
    assert!(html.contains("Admit") && html.contains("/office/1/accept/"));
    assert!(!html.contains("Old wording"));
    assert!(!html.contains("Review again") && !html.contains("/reopen-selected/"));
    let stale = [("selected", "2:2"), ("selected", "1:1")];
    let url = "/office/accept-selected/";
    viewer.post_form(url, &stale).await?.expect_status(403);
    editor
        .post_form("/office/1/reopen/", &[("version", "1")])
        .await?
        .expect_status(403);
    let receipt = editor.post_form(url, &stale).await?.expect_status(303);
    let page = editor
        .get(receipt.header("location").unwrap())
        .await?
        .expect_status(200);
    let html = page.text()?;
    assert!(
        html.contains(r#"data-id="1" data-code="rolled_back""#)
            && html.contains(r#"data-id="2" data-code="stale_version""#)
    );
    assert_eq!(app.audit("clinic.inbox", 1).await?.len(), 1);
    let jobs = app.jobs().ok_or(Error::Internal)?;
    assert!(!jobs.deliver_one().await?);
    editor
        .post_form(url, &[("selected", "1:1"), ("selected", "2:1")])
        .await?
        .expect_status(303);
    let receipt = editor
        .post_form("/office/reopen-selected/", &stale)
        .await?
        .expect_status(303);
    let page = editor
        .get(receipt.header("location").unwrap())
        .await?
        .expect_status(200);
    let html = page.text()?;
    assert!(
        html.contains(r#"data-id="1" data-code="stale_version""#)
            && html.contains(r#"data-id="2" data-code="completed""#)
    );
    assert!(html.contains("Review again") && html.contains("Admit"));
    assert_eq!(
        editor.get("/api/requests/1/").await?.json()?["accepted"],
        true
    );
    assert_eq!(
        editor.get("/api/requests/2/").await?.json()?["accepted"],
        false
    );
    for _ in 0..3 {
        assert!(jobs.deliver_one().await?);
    }
    assert!(!jobs.deliver_one().await?);
    app.close().await;
    Ok(())
}
