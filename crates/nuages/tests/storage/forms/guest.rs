//! The guest exception belongs to one declared browser form.
use super::reservation;
use nuages::prelude::*;
#[cfg(feature = "sqlite")]
use serde_json::json;
use std::time::Duration;

#[test]
fn guest_forms_need_accounts_and_distinct_logical_names() -> Result<()> {
    let root = tempfile::tempdir()?;
    let book = || reservation().guest().api("/api/book/");
    for site in [
        App::new("Desk").form(book()),
        App::new("Desk")
            .accounts(Accounts::username())
            .form(book().body_limit(0)),
        App::new("Desk")
            .accounts(Accounts::username())
            .form(book().rate_limit(0, Duration::from_secs(1))),
        App::new("Desk")
            .accounts(Accounts::username())
            .form(book())
            .form(reservation().guest().page("/other/", "Different form")),
    ] {
        assert!(matches!(
            site.api_only().project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn both_transports_share_one_submission_budget_per_browser() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = App::new("Desk").accounts(Accounts::username()).form(
        reservation()
            .guest()
            .body_limit(256)
            .rate_limit(1, Duration::from_secs(60))
            .page("/book/", "Book")
            .api("/api/book/"),
    );
    #[cfg(not(feature = "html"))]
    let site = site.api_only();
    let project = site.project(root.path())?;
    let spec = project.describe();
    let operation = &spec["paths"]["/api/book/"]["post"];
    assert_eq!(operation["x-guest"], true);
    assert_eq!(operation["security"], json!([{"session":[]}]));
    assert_eq!(operation["x-rate-limit"]["scope"], "session");
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut user = app.client();
    let data = json!({"guest":"Jo"});
    user.post_json("/api/book/", json!({"guest":"x".repeat(300)}))
        .await?
        .expect_status(413);
    #[cfg(feature = "html")]
    {
        user.get("/book/").await?.expect_status(200);
        user.post_form("/book/", &[("guest", &"x".repeat(300))])
            .await?
            .expect_status(413);
        user.post_form("/book/", &[("guest", "Jo")])
            .await?
            .expect_status(303);
    }
    #[cfg(not(feature = "html"))]
    user.post_json("/api/book/", data.clone())
        .await?
        .expect_status(200);
    let limited = user
        .post_json("/api/book/", data.clone())
        .await?
        .expect_status(429);
    assert!(limited.header("retry-after").is_some());
    app.client()
        .post_json("/api/book/", data)
        .await?
        .expect_status(200);
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn explicit_blank_and_omission_have_distinct_guest_receipts() -> Result<()> {
    #[derive(Model)]
    #[model(name = "desk.Delivery", table = "blank_receipts")]
    #[schema(fields(id, note, blob))]
    struct Delivery {
        id: Key<Self>,
        #[column(unique, max_len = 64)]
        receipt: String,
        #[column(blank, default = "initial")]
        note: String,
        blob: Option<Binary>,
    }
    let app = App::new("Desk")
        .accounts(Accounts::username())
        .model::<Delivery>()
        .form(
            FormView::new(
                "send",
                Form::new()
                    .field(Input::for_create(Delivery::NOTE))
                    .field(Input::for_create(Delivery::BLOB)),
                || json!({"type":"object"}),
                |ctx, values| async move {
                    let stored = ctx
                        .insert_once(Delivery::RECEIPT, values.create_assignments::<Delivery>()?)
                        .await?;
                    ctx.json(json!({"stored":stored}))
                },
            )
            .guest()
            .api("/send/"),
        )
        .test()
        .await?;
    let mut browser = app.client();
    for (payload, stored) in [
        (json!({}), true),
        (json!({"note":""}), true),
        (json!({"note":""}), false),
        (json!({"note":"","blob":null}), false),
        (json!({"note":"","blob":""}), true),
        (json!({"note":"","blob":""}), false),
    ] {
        let response = browser
            .post_json("/send/", payload)
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(response["stored"], stored);
    }
    let notes = app
        .scope(
            Delivery::query()
                .order_by(|d| d.id.asc())
                .values(|d| d.note)
                .all(),
        )
        .await?;
    assert_eq!(notes, ["initial", "", ""]);
    let blobs = app
        .scope(
            Delivery::query()
                .order_by(|d| d.id.asc())
                .values(|d| d.blob)
                .all(),
        )
        .await?;
    assert_eq!(blobs, [None, None, Some(Binary::default())]);
    app.close().await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn a_delayed_guest_insert_rechecks_a_revoked_browser_inside_the_write() -> Result<()> {
    use std::sync::Arc;
    use tokio::sync::Notify;

    #[derive(Model)]
    #[model(name = "desk.Submission", table = "desk_submission")]
    #[schema(fields(id, body))]
    struct Submission {
        id: Key<Self>,
        #[column(unique, max_len = 64)]
        receipt: String,
        body: String,
    }

    let root = tempfile::tempdir()?;
    let ready = Arc::new(Notify::new());
    let proceed = Arc::new(Notify::new());
    let message = |name: &'static str| {
        let wait = ready.clone();
        let resume = proceed.clone();
        FormView::new(
            name,
            Form::new().field(Input::for_create(Submission::BODY)),
            || json!({"type":"object"}),
            move |ctx, values| {
                let wait = wait.clone();
                let resume = resume.clone();
                async move {
                    if name == "desk.delayed" {
                        wait.notify_one();
                        resume.notified().await;
                    }
                    let stored = ctx
                        .insert_once(
                            Submission::RECEIPT,
                            vec![Submission::BODY.set(values.text("body")?.into())],
                        )
                        .await?;
                    ctx.json(json!({"stored":stored}))
                }
            },
        )
    };
    let project = App::new("Desk")
        .accounts(Accounts::username())
        .model::<Submission>()
        .form(message("desk.direct").api("/direct/"))
        .form(message("desk.general").guest().api("/general/"))
        .form(message("desk.events").guest().api("/events/"))
        .form(message("desk.delayed").guest().api("/message/"))
        .api_only()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let member = app.test_user("member").await?;
    let mut browser = member.login().await?;
    // A normal form has no guest insertion capability. Two guest forms
    // that share a destination still have independent submission identities.
    browser
        .post_json("/direct/", json!({"body":"Note"}))
        .await?
        .expect_status(403);
    for path in ["/general/", "/events/"] {
        let sent = browser
            .post_json(path, json!({"body":"Note"}))
            .await?
            .expect_status(200);
        assert_eq!(sent.json()?["stored"], true);
    }

    let (reply, revoked) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            browser.post_json("/message/", json!({"body":"Note"})),
            async {
                ready.notified().await;
                let result = app.auth()?.revoke_all(member.id()).await;
                proceed.notify_one();
                result
            }
        )
    })
    .await
    .map_err(|_| Error::Timeout)?;
    revoked?;
    reply?.expect_status(403);
    let mut tx = app.transaction().await?;
    assert_eq!(
        tx.count(&QuerySet::<Submission>::new(Filter::all()))
            .await?,
        2
    );
    tx.rollback().await?;
    app.close().await;
    Ok(())
}
