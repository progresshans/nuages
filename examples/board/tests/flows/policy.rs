//! Boundary tests for the assembled app. Raw SQL here observes state and
//! injects one audit failure; every user operation goes through the router.
use nuages::{Application, Client, Error, Project, Result};
use serde_json::{Value, json};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use tempfile::TempDir;

const PASSWORD: &str = "paper plane over the valley";

struct Fixture {
    dir: TempDir,
    project: Project,
    app: Application,
    db: SqliteConnection,
}

impl Fixture {
    async fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let project = board_app::app().project(dir.path())?;
        project.migrations().make()?;
        project.migration_command("apply").await?;
        let app = project.start().await?;
        let db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(project.database_path().expect("local SQLite")),
        )
        .await?;
        Ok(Self {
            dir,
            project,
            app,
            db,
        })
    }
    async fn account(&self, name: &str, staff: bool, permission: bool) -> Result<Client> {
        let auth = self.app.auth()?;
        let user = auth.create_user(name, PASSWORD).await?;
        if staff {
            auth.set_staff(user.id, true).await?;
        }
        if permission {
            auth.set_permission("editors", "board.publish", true)
                .await?;
            auth.set_membership(user.id, "editors", true).await?;
        }
        self.login(name).await
    }
    async fn login(&self, name: &str) -> Result<Client> {
        let mut c = self.app.client();
        c.post_json(
            "/api/auth/login/",
            json!({"username":name,"password":PASSWORD}),
        )
        .await?
        .expect_status(200);
        Ok(c)
    }
}

async fn draft(c: &mut Client, title: &str) -> Result<Value> {
    c.post_json(
        "/api/articles/",
        json!({"title":title,"content":"draft text"}),
    )
    .await?
    .expect_status(201)
    .json()
}

#[tokio::test]
async fn staff_cli_changes_only_the_named_group() -> Result<()> {
    let f = Fixture::new().await?;
    let auth = f.app.auth()?;
    auth.create_user("reviewer", PASSWORD).await?;
    let peer = auth.create_user("colleague", PASSWORD).await?;
    let unrelated = auth.create_user("unrelated", PASSWORD).await?;
    auth.set_membership(peer.id, "press team", true).await?;
    auth.set_membership(unrelated.id, "editors", true).await?;
    let staff = |args: &[&str]| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_board"));
        command
            .current_dir(f.dir.path())
            .env_remove("DATABASE_URL")
            .args(["manage", "staff"])
            .args(args);
        command
    };

    let old = staff(&["reviewer", "board.publish"]).output()?;
    assert!(!old.status.success());
    let diagnostic = String::from_utf8_lossy(&old.stderr);
    assert!(diagnostic.contains("--group") && diagnostic.contains("--grant"));
    assert!(!auth.find_user("reviewer").await?.is_staff());
    assert!(!auth.find_user("unrelated").await?.can("board.publish"));

    // Even an invalid database configuration must not hide the migration advice.
    let incomplete = staff(&["reviewer", "--group", "press team"])
        .env("DATABASE_URL", "")
        .output()?;
    assert!(!incomplete.status.success());
    assert!(String::from_utf8_lossy(&incomplete.stderr).contains("--grant"));

    let status = staff(&["unrelated"]).output()?;
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let grant = staff(&[
        "reviewer",
        "--group",
        "press team",
        "--grant",
        "board.publish",
    ])
    .output()?;
    assert!(
        grant.status.success(),
        "{}",
        String::from_utf8_lossy(&grant.stderr)
    );
    let reviewer = auth.find_user("reviewer").await?;
    assert!(reviewer.is_staff() && reviewer.can("board.publish"));
    let peer = auth.find_user("colleague").await?;
    assert!(!peer.is_staff() && peer.can("board.publish"));
    let unrelated = auth.find_user("unrelated").await?;
    assert!(unrelated.is_staff() && !unrelated.can("board.publish"));
    #[cfg(feature = "html")]
    {
        f.login("reviewer")
            .await?
            .get("/admin/articles/")
            .await?
            .expect_status(200);
        f.login("unrelated")
            .await?
            .get("/admin/articles/")
            .await?
            .expect_status(403);
    }
    Ok(())
}

#[tokio::test]
async fn actor_scope_redaction_and_atomic_fields_hold_across_views() -> Result<()> {
    let mut f = Fixture::new().await?;
    let mut writer = f.account("author", false, false).await?;
    let mut other = f.account("visitor", true, false).await?;
    let mut reviewer = f.account("reviewer", false, true).await?;
    let item = draft(&mut writer, "100%_완료").await?;
    let id = item["id"].as_str().unwrap();
    let url = format!("/api/articles/{id}/");
    let card_url = format!("/api/cards/{id}/");
    let publish = format!("{url}publish/");
    #[cfg(feature = "html")]
    for client in [&mut reviewer, &mut other] {
        client.get("/admin/articles/").await?.expect_status(403);
    }
    other.get(&url).await?.expect_status(404);
    other
        .patch_json(&url, json!({"version":1,"title":"new"}))
        .await?
        .expect_status(404);
    for path in ["/api/articles/", "/api/articles/?q=100", "/api/mine/"] {
        assert_eq!(other.get(path).await?.json()?["items"], json!([]));
    }
    writer
        .post_json(
            "/api/articles/",
            json!({"title":"shadow","content":"text","author_id":1}),
        )
        .await?
        .expect_status(403);
    writer
        .patch_json(
            &url,
            json!({"version":1,"title":"bad","review_note":"secret"}),
        )
        .await?
        .expect_status(403);
    writer
        .post_json(&publish, json!({"version":1}))
        .await?
        .expect_status(403);
    writer
        .patch_json(&url, json!({"title":"missing revision"}))
        .await?
        .expect_status(422);
    assert_eq!(writer.get(&url).await?.json()?, item);
    assert_eq!(writer.get("/api/cards/").await?.json()?["items"], json!([]));
    writer.get(&card_url).await?.expect_status(404);
    assert_eq!(
        writer.get("/api/mine/").await?.json()?["items"],
        json!([item])
    );
    draft(&mut writer, "1000x완료").await?;
    let first = writer
        .get("/api/mine/?size=1")
        .await?
        .expect_status(200)
        .json()?;
    let second = writer
        .get("/api/mine/?size=1&page=2")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(first["items"][0]["title"], "1000x완료");
    assert_eq!(first["has_next"], true);
    assert_eq!(second["items"], json!([item]));
    assert_eq!(second["has_next"], false);
    for size in ["0", "-1", "11"] {
        writer
            .get(&format!("/api/mine/?size={size}"))
            .await?
            .expect_status(400);
    }
    assert_eq!(
        writer.get("/api/articles/?q=%25_").await?.json()?["items"],
        json!([item])
    );
    writer
        .get("/api/articles/?sort=review_note")
        .await?
        .expect_status(400);
    let edit = reviewer
        .patch_json(&url, json!({"version":1,"review_note":"private text"}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(edit["version"], 2);
    assert_eq!(edit["review_note"], "private text");
    assert!(writer.get(&url).await?.json()?.get("review_note").is_none());
    let visible = reviewer
        .post_json(&publish, json!({"version":2}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(visible["version"], 3);
    assert_eq!(visible["published"], true);
    writer
        .patch_json(&url, json!({"version":2,"title":"stale"}))
        .await?
        .expect_status(403);
    let stale = reviewer
        .patch_json(&url, json!({"version":2,"title":"stale"}))
        .await?;
    assert_eq!(stale.expect_status(409).json()?["code"], "stale_version");
    let mut guest = f.app.client();
    let public = guest.get(&url).await?.expect_status(200).json()?;
    assert!(public.get("review_note").is_none());
    let cards = guest.get("/api/cards/").await?.expect_status(200).json()?;
    assert_eq!(
        cards["items"],
        json!([{"id":id,"title":"100%_완료","author":public["author"]}])
    );
    assert_eq!(
        guest.get(&card_url).await?.expect_status(200).json()?,
        cards["items"][0]
    );
    let mut tx = f.app.transaction().await?;
    let mut report = tx
        .resource::<board_app::Article>("board.cards")?
        .filter_expr(board_app::Article::TITLE.contains("100%_"));
    assert_eq!(report.page(1).await?.into_json(), cards);
    assert_eq!(
        tx.resource::<board_app::Article>("board.cards")?
            .get(id.parse::<nuages::data::Key<board_app::Article>>()?)
            .await?,
        cards["items"][0]
    );
    assert!(matches!(
        tx.resource::<board_app::Article>("board.cards")?
            .filter_expr(board_app::Article::CONTENT.contains("draft"))
            .page(1)
            .await,
        Err(Error::Forbidden)
    ));
    tx.rollback().await?;
    guest
        .post_json("/api/cards/", json!({}))
        .await?
        .expect_status(405);
    let description = f.project.describe();
    let card = &description["paths"]["/api/cards/{id}/"]["get"]["responses"]["200"]["content"]["application/json"]
        ["schema"]["properties"];
    assert!(
        card.get("content").is_none()
            && card.get("review_note").is_none()
            && card.get("title").is_some()
    );
    let events: Vec<String> = sqlx::query_scalar("SELECT changed_fields FROM nuages_audit")
        .fetch_all(&mut f.db)
        .await?;
    assert!(!events.iter().any(|s| s.contains("private text")));
    Ok(())
}

#[tokio::test]
async fn failed_audit_unwinds_publish_and_pending_job_before_retry_and_restart() -> Result<()> {
    let mut f = Fixture::new().await?;
    let mut editor = f.account("staff", true, true).await?;
    let item = draft(&mut editor, "draft").await?;
    let url = format!("/api/articles/{}/", item["id"].as_str().unwrap());
    let action = format!("{url}publish/");
    sqlx::raw_sql(
        "CREATE TRIGGER break_audit BEFORE INSERT ON nuages_audit
        WHEN NEW.action='board.publish' BEGIN SELECT RAISE(ABORT, 'do not expose this'); END;",
    )
    .execute(&mut f.db)
    .await?;
    let failed = editor
        .post_json(&action, json!({"version":1}))
        .await?
        .expect_status(500);
    assert!(!failed.text()?.contains("do not expose"));
    assert_eq!(editor.get(&url).await?.json()?, item);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM nuages_outbox")
            .fetch_one(&mut f.db)
            .await?,
        0
    );
    sqlx::query("DROP TRIGGER break_audit")
        .execute(&mut f.db)
        .await?;
    let posted = editor
        .post_json(&action, json!({"version":1}))
        .await?
        .expect_status(200);
    let correlation = posted.header("x-request-id").unwrap().to_owned();
    let audits = sqlx::query_as::<_, (String, i64)>(
        "SELECT request_id,version FROM nuages_audit WHERE action='board.publish'",
    )
    .fetch_all(&mut f.db)
    .await?;
    assert_eq!(audits, vec![(correlation, 2)]);
    f.db.close().await?;
    f.app.close().await;
    let reopened = f.project.start().await?;
    let jobs = reopened.jobs().ok_or(Error::Internal)?;
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    assert_eq!(jobs.notifications().await?.len(), 1);
    let public = reopened
        .client()
        .get(&url)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(public["version"], 2);
    assert_eq!(public["published"], true);
    reopened.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn two_sessions_cannot_overwrite_the_same_revision() -> Result<()> {
    let app = board_app::app().test().await?;
    let writer = app.test_user("writer").await?;
    let mut a = writer.login().await?;
    let mut b = writer.login().await?;
    let first = draft(&mut a, "initial").await?;
    let url = format!("/api/articles/{}/", first["id"].as_str().unwrap());
    let (left, right) = tokio::join!(
        a.patch_json(&url, json!({"title":"left","version":1})),
        b.patch_json(&url, json!({"title":"right","version":1})),
    );
    let mut statuses = [left?.status(), right?.status()];
    statuses.sort();
    assert_eq!(statuses, [200, 409]);
    let current = a.get(&url).await?.json()?;
    assert_eq!(current["version"], 2);
    assert_eq!(current["content"], "draft text");
    let mut db =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(app.database_path()))
            .await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM nuages_audit WHERE action='edit'")
            .fetch_one(&mut db)
            .await?,
        1
    );
    db.close().await?;
    a.delete(&format!("{url}?version=1"))
        .await?
        .expect_status(409);
    b.delete(&format!("{url}?version=2"))
        .await?
        .expect_status(204);
    a.get(&url).await?.expect_status(404);
    app.close().await
}

// A host may have used the module's model for local reports before adding
// its protected API and admin. The old direct query must no longer run.
#[tokio::test]
async fn mounting_the_notice_admin_explains_and_enforces_the_new_read_path() -> Result<()> {
    use desk_kit::{NOTICES, Notice};
    use nuages::prelude::*;

    let dir = tempfile::tempdir()?;
    let host = || board_app::app().model::<Notice>();
    let first = host().project(dir.path())?;
    assert!(first.has_direct_access::<Notice>());
    assert!(first.diagnostics().is_empty());
    let mounted = || desk_kit::notices(host());
    let site = mounted().project(dir.path())?;
    assert!(!site.has_direct_access::<Notice>());
    assert_eq!(
        serde_json::to_value(site.diagnostics())?,
        serde_json::to_value(mounted().diagnostics(dir.path()))?
    );
    let plan = &site.access_plan()[Notice::NAME];
    assert!(plan.audit_required && plan.staff_permissions && !plan.direct);
    let warning = site
        .diagnostics()
        .iter()
        .find(|c| c.code() == "nuages.model.restricted")
        .unwrap();
    assert!(!warning.is_error());
    assert_eq!(warning.reports(), &[NOTICES]);
    assert_eq!(warning.reports(), plan.reports.as_slice());
    let note = serde_json::to_value(warning)?;
    assert_eq!(note["subject"], "desk.Notice");
    assert_eq!(note["location"]["file"], "policy.rs");
    assert_eq!(note["related"]["file"], "lib.rs");
    assert!(!warning.to_string().contains(env!("CARGO_MANIFEST_DIR")));
    // Registration order does not change the origin or the available read.
    let reversed = desk_kit::notices(board_app::app())
        .model::<Notice>()
        .project(dir.path())?;
    let note = reversed
        .diagnostics()
        .iter()
        .find(|c| c.code() == "nuages.model.restricted")
        .unwrap();
    assert_eq!(note.reports(), &[NOTICES]);
    assert_eq!(serde_json::to_value(note)?["location"]["file"], "policy.rs");
    assert!(dir.path().read_dir()?.next().is_none());

    first.migrations().make()?;
    first.migration_command("apply").await?;
    let old = first.start().await?;
    let mut tx = old.transaction().await?;
    let entry = tx
        .insert(vec![
            Notice::TITLE.set("Schedule".into()),
            Notice::BODY.set("Check the rota".into()),
            Notice::PUBLISHED.set(true),
        ])
        .await?;
    tx.commit().await?;
    old.close().await;

    site.migrations().make()?;
    site.migration_command("apply").await?;
    let app = site.start().await?;
    let mut plain = app.transaction().await?;
    assert!(matches!(
        plain.count(&Notice::query()).await,
        Err(Error::Forbidden)
    ));
    plain.rollback().await?;
    let staff = app
        .test_staff::<Notice>("notice-reader", &[Permission::View])
        .await?;
    let mut report = staff.snapshot().await?;
    let visible = report
        .resource::<Notice>(warning.reports()[0])?
        .get(entry.id)
        .await?;
    assert_eq!(visible["title"], "Schedule");
    report.commit().await?;
    let mut reader = staff.login().await?;
    reader.get("/api/notices/").await?.expect_status(200);
    #[cfg(feature = "html")]
    reader.get("/admin/notices/").await?.expect_status(200);
    let public = app
        .client()
        .get("/api/notices/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(public["items"], json!([]));
    app.close().await;
    Ok(())
}

#[test]
fn invalid_account_settings_identify_the_failing_component_without_opening_the_database()
-> Result<()> {
    use nuages::auth::Accounts;
    let dir = tempfile::tempdir()?;
    let invalid = || board_app::app().accounts(Accounts::username().login_failure_limit(0, 300));
    let issues = invalid().diagnostics(dir.path());
    assert!(
        issues
            .iter()
            .any(|issue| issue.is_error() && issue.code() == "nuages.accounts.settings")
    );
    assert!(matches!(
        invalid().project(dir.path()),
        Err(Error::Invalid("invalid account limits"))
    ));
    assert!(dir.path().read_dir()?.next().is_none());
    Ok(())
}

#[tokio::test]
async fn a_reader_recovers_after_restart_and_the_worker_delivers_only_ready_digests() -> Result<()>
{
    use nuages::{
        data::assert_queries,
        mail::{Mail, Mailer},
        prelude::*,
        tasks::{Outcome, State, Task, TaskInput, TaskKey},
    };
    use std::time::Duration;

    const DIGEST: TaskKey = TaskKey::new("board.digest", 1);
    let inbox = Mailer::local();
    let delivery = inbox.clone();
    let retry = TaskRetry::max_attempts(2, Duration::from_secs(10), Duration::from_secs(20));
    let digest = Task::external(DIGEST, retry, move |ctx| {
        let mailer = delivery.clone();
        async move {
            let TaskInput::Job { reference, .. } = ctx.input() else {
                return Outcome::Stop;
            };
            if reference == "uncertain" {
                return Outcome::Unknown;
            }
            let mail = Mail::new("desk@example.test", "Board", "Check pending articles")
                .unwrap()
                .delivery_id(ctx.id())
                .unwrap();
            mailer.send(mail).await.unwrap();
            Outcome::Done
        }
    });
    let app = board_app::app()
        .accounts(Accounts::email().local_mailbox().reset_url("/reset/"))
        .commands()
        .task(digest)
        .test()
        .await?;
    let db = app.database_path().to_owned();
    let email = "reader@example.test";
    let owner = app.test_verified_user("reader", email).await?;
    let mut reader = owner.login().await?;
    let row = draft(&mut reader, "Review tomorrow").await?;
    let mut report = owner.snapshot().await?;
    let mut mine = report.resource::<board_app::Article>("board.articles")?;
    assert_eq!(assert_queries(1, mine.count()).await?, 1);
    report.commit().await?;
    reader
        .post_json("/api/auth/password/reset/", json!({"email":email}))
        .await?
        .expect_status(204);
    let messages = app.take_account_mail()?;
    assert_eq!(messages.len(), 1);
    assert!(messages[0].to == email && !messages[0].is_verification());
    drop(reader);

    let receipt = app.tasks().enqueue(DIGEST, "today").await?;
    let unknown = app.tasks().enqueue(DIGEST, "uncertain").await?;
    let later = app
        .tasks()
        .enqueue_at(DIGEST, "later", "2099-06-01T12:00:00Z".parse()?)
        .await?;
    let app = app.restart().await?;
    assert_eq!(app.database_path(), db);
    assert!(inbox.take().is_none() && app.take_account_mail()?.is_empty());
    assert_eq!(app.run_ready_tasks(0).await?, 0);
    assert_eq!(app.run_ready_tasks(1).await?, 1);
    assert_eq!(app.tasks().backlog().await?.due, 1);
    assert_eq!(app.run_ready_tasks(3).await?, 1);
    assert_eq!(app.tasks().get(&receipt).await?.state, State::Done);
    assert_eq!(app.tasks().get(&unknown).await?.state, State::Unknown);
    assert_eq!(app.tasks().get(&later).await?.attempts, 0);
    assert_eq!(app.run_ready_tasks(1).await?, 0);
    assert_eq!(inbox.take().unwrap().id(), Some(receipt.as_str()));
    assert!(inbox.take().is_none());

    let pw = UuidKey::<()>::new_v4()?.to_string();
    let mut fresh = app.client();
    fresh
        .post_json(
            "/api/auth/password/confirm/",
            json!({
                "token":messages[0].token, "password":pw, "password_confirm":pw,
            }),
        )
        .await?
        .expect_status(204);
    fresh
        .post_json("/api/auth/login/", json!({"email":email,"password":pw}))
        .await?
        .expect_status(200);
    let drafts = fresh.get("/api/mine/").await?.expect_status(200).json()?;
    assert_eq!(drafts["items"][0]["id"], row["id"]);
    app.close().await?;
    assert!(!db.exists());
    Ok(())
}
