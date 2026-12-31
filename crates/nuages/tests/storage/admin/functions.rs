use super::{Request, sign_in, start};
use nuages::{
    prelude::*,
    tasks::{Outcome, Task, TaskKey},
};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

#[derive(Model)]
#[model(name = "archive.Item", table = "staff_item")]
struct Item {
    id: Key<Self>,
    #[column(max_len = 32)]
    title: String,
    #[column(default = false)]
    archived: bool,
    #[column(private)]
    memo: Option<String>,
    version: Revision,
}

#[derive(Model)]
#[model(name = "archive.Log", table = "staff_log")]
struct Log {
    id: Key<Self>,
    title: String,
}

async fn archive(items: AdminSelection<Item>) -> Result<AdminResult> {
    items.update(|i| i.archived.set(true))
}

pub(super) fn confirmation(body: &str) -> &str {
    body.split_once("name=\"confirmed\" value=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
}

#[tokio::test]
async fn selected_actions_share_history_filters_versions_and_callback_transaction() -> Result<()> {
    let root = tempfile::tempdir()?;
    let notify = Arc::new(AtomicUsize::new(0));
    let delivered = notify.clone();
    let app = start(
        root.path(),
        App::new("Archive").model::<Log>().admin(|admin| {
            admin
                .register::<Item>()
                .at("/archive/")
                .list(|i| (i.title, i.archived))
                .search(|i| i.title)
                .action("archive", archive)
                .action_with(
                    AdminAction::new("restore", move |mut items: AdminSelection<Item>| {
                        let delivered = delivered.clone();
                        async move {
                            let value = items.input().text("reason")?.to_owned();
                            items.insert(Log::TITLE.set(value)).await?;
                            items.after_commit(move || {
                                delivered.fetch_add(1, Ordering::SeqCst);
                            })?;
                            Ok(items
                                .update(|i| i.archived.set(false))?
                                .message("Restored <items>"))
                        }
                    })
                    .confirm("Restore these items?")
                    .form(Form::new().field(Input::text("reason").required()))
                    .on_detail()
                    .allow_all(),
                )
                .action("bad", |mut items: AdminSelection<Item>| async move {
                    items
                        .insert(Log::TITLE.set("must roll back".into()))
                        .await?;
                    items.update(|i| i.memo.set(Some("private".into())))
                })
                .action_with(
                    AdminAction::new("download", |items: AdminSelection<Item>| async move {
                        let titles = items.values(|i| i.title)?;
                        Ok(items.respond(Response::json_attachment("titles.json", titles)?))
                    })
                    .read_only(),
                );
        }),
    )
    .await?;
    let mut staff = app
        .test_staff::<Item>("editor", &[Permission::View, Permission::Change])
        .await?
        .login()
        .await?;
    let mut viewer = app
        .test_staff::<Item>("reader", &[Permission::View])
        .await?
        .login()
        .await?;
    let create = |name: &str| app.scope(Item::create([Item::TITLE.set(name.into())]));
    create("One").await?;
    create("Two").await?;
    let list = "/archive/actions/archive/";
    let item = &[("selected", "1:1")];
    let selected = &[("selected", "2:1"), ("selected", "1:1")];
    let page = viewer.get("/archive/").await?.expect_status(200);
    assert!(page.text()?.contains("download"));
    assert!(
        !page
            .text()?
            .replace("&#x2f;", "/")
            .contains("/actions/archive/")
    );
    viewer.post_form(list, item).await?.expect_status(403);
    let download = viewer
        .post_form("/archive/actions/download/", selected)
        .await?
        .expect_status(200);
    assert_eq!(download.json()?, json!(["One", "Two"]));
    staff
        .post_form("/archive/actions/bad/", item)
        .await?
        .expect_status(403);
    assert_eq!(app.scope(Log::count()).await?, 0);
    staff
        .post_form("/archive/actions/archive/?q=Two", item)
        .await?
        .expect_status(404);
    staff
        .post_form(list, &[("selected", "1:1"), ("selected", "1:1")])
        .await?
        .expect_status(400);
    staff
        .post_form(list, &[("selected", "1:1"), ("selected", "2:2")])
        .await?
        .expect_status(409);
    assert_eq!(
        app.scope(Item::filter(|i| i.archived.eq(true)).count())
            .await?,
        0
    );
    staff.post_form(list, selected).await?.expect_status(303);
    assert_eq!(
        app.scope(Item::filter(|i| i.archived.eq(true)).count())
            .await?,
        2
    );
    let prompt = "/archive/actions/restore/?q=One";
    let across = staff
        .post_form(prompt, &[("across", "1")])
        .await?
        .expect_status(200);
    assert!(across.text()?.contains("Restore these items?"));
    let token = confirmation(across.text()?);
    create("One more").await?;
    staff
        .post_form(
            prompt,
            &[
                ("across", "1"),
                ("confirmed", token),
                ("reason", "added a row"),
            ],
        )
        .await?
        .expect_status(409);
    assert_eq!(app.scope(Log::count()).await?, 0);
    let detail = "/archive/1/actions/restore/";
    let preview = staff
        .post_form(detail, &[("version", "2")])
        .await?
        .expect_status(200);
    let token = confirmation(preview.text()?);
    let confirm = &[("version", "2"), ("confirmed", token)];
    staff.post_form(detail, confirm).await?.expect_status(422);
    assert_eq!(app.scope(Log::count()).await?, 0);
    let done = staff
        .post_form(
            detail,
            &[("version", "2"), ("confirmed", token), ("reason", "reopen")],
        )
        .await?
        .expect_status(303);
    let receipt = staff
        .get(done.header("location").unwrap())
        .await?
        .expect_status(200);
    assert!(receipt.text()?.contains("Restored &lt;items&gt;"));
    assert_eq!(app.scope(Log::one()).await?.title, "reopen");
    assert_eq!(notify.load(Ordering::SeqCst), 1);
    let key = Key::<Item>::new(1)?;
    let log = app.audit_key::<Item>(Item::ADMIN_RESOURCE, key).await?;
    assert_eq!(
        log.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
        ["archive", "restore"]
    );
    assert_eq!(log[1].fields, ["archived"]);
    let all = staff
        .post_form(prompt, &[("across", "1")])
        .await?
        .expect_status(200);
    let token = confirmation(all.text()?);
    staff
        .post_form(
            prompt,
            &[("across", "1"), ("confirmed", token), ("reason", "all")],
        )
        .await?
        .expect_status(303);
    assert_eq!(
        app.scope(Item::filter(|i| i.archived.eq(true)).count())
            .await?,
        1
    );
    assert_eq!(app.scope(Log::count()).await?, 2);
    assert_eq!(notify.load(Ordering::SeqCst), 2);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn protected_callbacks_recheck_scope_field_access_and_queue_the_committed_revision()
-> Result<()> {
    const INBOX: ResourceHandle<Request> = ResourceHandle::new("clinic.inbox");
    const JOB: TaskKey = TaskKey::new("clinic.notify", 1);
    let sends = Arc::new(AtomicUsize::new(0));
    let seen = sends.clone();
    let root = tempfile::tempdir()?;
    let app = start(
        root.path(),
        App::new("Clinic")
            .commands()
            .model::<Log>()
            .mount(
                INBOX
                    .builder()
                    .default_api()
                    .on_update(|mut view| async move {
                        // The action callback has already returned. Its writer still
                        // owns the same transaction until the last record succeeds.
                        assert!(matches!(Log::count().await, Err(Error::Schema(_))));
                        view.insert(vec![Log::TITLE.set("writer".into())]).await?;
                        view.save().await
                    }),
            )
            .task(Task::idempotent(
                JOB,
                TaskRetry::max_attempts(1, Duration::from_secs(1), Duration::from_secs(5)),
                move |ctx| {
                    let seen = seen.clone();
                    async move {
                        match ctx.resource::<Request>().await {
                            Ok((_, row)) if row.title == "Edited" => {
                                seen.fetch_add(1, Ordering::SeqCst);
                                Outcome::Done
                            }
                            _ => Outcome::Stop,
                        }
                    }
                },
            ))
            .admin(|admin| {
                admin
                    .resource(INBOX)
                    .list(|r| (r.title, r.note))
                    .action_with(
                        AdminAction::new("mark", |items: AdminSelection<Request>| async move {
                            assert!(matches!(Log::count().await, Err(Error::Schema(_))));
                            items.update(|r| r.title.set("Edited".to_owned()))
                        })
                        .enqueue(JOB)
                        .on_detail(),
                    )
                    .action_with(
                        AdminAction::new("export", |items: AdminSelection<Request>| async move {
                            let notes = items.values(|r| r.note)?;
                            Ok(items.respond(Response::json_attachment("notes.json", notes)?))
                        })
                        .read_only(),
                    )
                    .action("rewrite", |items: AdminSelection<Request>| async move {
                        items.update(|r| r.note.set(Some("changed".to_owned())))
                    });
            }),
    )
    .await?;
    let mut writer = sign_in(&app, "editor", true).await?;
    let mut reader = sign_in(&app, "viewer", false).await?;
    for accepted in [false, true] {
        writer
            .post_json(
                "/api/inbox/",
                json!({"title":"Seed","note":"private","accepted":accepted}),
            )
            .await?
            .expect_status(201);
    }
    let selected = &[("selected", "1:1")];
    let mark = "/admin/inbox/actions/mark/";
    reader.post_form(mark, selected).await?.expect_status(403);
    reader
        .post_form("/admin/inbox/actions/export/", selected)
        .await?
        .expect_status(403);
    writer
        .post_form("/admin/inbox/actions/export/", &[("selected", "2:1")])
        .await?
        .expect_status(403);
    writer
        .post_form(
            "/admin/inbox/actions/rewrite/",
            &[("selected", "1:1"), ("selected", "2:1")],
        )
        .await?
        .expect_status(403);
    let original = writer.get("/api/inbox/1/").await?.json()?;
    assert_eq!(original["version"], 1);
    assert_eq!(original["note"], "private");
    assert!(app.tasks().list().await?.is_empty());
    assert_eq!(app.scope(Log::count()).await?, 0);
    writer.post_form(mark, selected).await?.expect_status(303);
    assert_eq!(app.scope(Log::count()).await?, 1);
    let tasks = app.tasks().list().await?;
    assert_eq!(tasks.len(), 1);
    let log = app
        .audit_key::<Request>("clinic.inbox", Key::<Request>::new(1)?)
        .await?;
    assert_eq!(log.last().unwrap().action, "mark");
    assert_eq!(
        tasks[0].request_id.as_deref(),
        Some(log.last().unwrap().request_id.as_str())
    );
    assert!(app.tasks().run_one().await?);
    assert_eq!(sends.load(Ordering::SeqCst), 1);
    app.close().await;
    Ok(())
}

#[test]
fn invalid_actions_fail_at_registration() -> Result<()> {
    let root = tempfile::tempdir()?;
    for action in [
        AdminAction::new("edit", archive),
        AdminAction::new("x/y", archive),
        AdminAction::new("archive", archive),
        AdminAction::new("details", archive)
            .detail_only()
            .allow_all(),
        AdminAction::new("input", archive).form(Form::new().field(Input::text("selected"))),
    ] {
        let app = App::new("Items")
            .accounts(Accounts::username())
            .admin(|admin| {
                admin
                    .register::<Item>()
                    .action("archive", archive)
                    .action_with(action);
            });
        assert!(matches!(app.project(root.path()), Err(Error::Schema(_))));
    }
    Ok(())
}
