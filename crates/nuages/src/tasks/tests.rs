use super::*;
use crate::{Project, db};
use tokio::sync::Notify;

const KEY: TaskKey = TaskKey::new("cleanup", 1);
const RETRY: Retry = Retry::new(3, Duration::from_secs(20), Duration::from_secs(30));

fn daily() -> Result<Schedule> {
    Ok(
        Schedule::daily("morning", KEY, "UTC", "00:00".parse()?, Missed::Latest)
            .starting("2000-01-01".parse()?),
    )
}

async fn project(root: &tempfile::TempDir, task: Task) -> Result<Project> {
    let project = App::new("Tasks")
        .connections(1)
        .api_only()
        .task(task)
        .schedule(daily()?)
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    Ok(project)
}

#[test]
fn declarations_require_recoverable_names_versions_and_schedules() -> Result<()> {
    let root = tempfile::tempdir()?;
    let task = || Task::external(KEY, RETRY, |_| async { Outcome::Done });
    let app = || App::new("Tasks");
    for invalid in [
        app().schedule(daily()?),
        app().task(task()).task(task()),
        app().task(task().timeout(Duration::ZERO)),
        app().task(task()).schedule(daily()?).schedule(daily()?),
        app().task(task()).schedule(Schedule::daily(
            "bad",
            KEY,
            "Etc/Unknown",
            "09:00".parse()?,
            Missed::All,
        )),
        app().task(Task::idempotent(TaskKey::new("v", 0), RETRY, |_| async {
            Outcome::Done
        })),
        app().task(Task::external(
            KEY,
            Retry::new(1, Duration::from_millis(1), Duration::from_secs(3)),
            |_| async { Outcome::Done },
        )),
    ] {
        assert!(invalid.project(root.path()).is_err());
    }
    assert_eq!(RETRY.delay(1), Some(20));
    assert_eq!(RETRY.delay(2), Some(30));
    assert_eq!(RETRY.delay(3), None);
    Ok(())
}

// Advance just one durable claim instead of sleeping on a real clock.
async fn due(app: &Application, id: &str) -> Result<()> {
    db::query("UPDATE nuages_task SET ready_at=0 WHERE id=?")
        .bind(id)
        .execute(&app.state.pool)
        .await?;
    Ok(())
}

#[tokio::test]
async fn interrupted_work_is_recovered_only_under_its_registered_contract() -> Result<()> {
    for external in [true, false] {
        let dir = tempfile::tempdir()?;
        let started = Arc::new(Notify::new());
        let gate = started.clone();
        let handler = move |ctx: TaskContext| {
            let gate = gate.clone();
            async move {
                if ctx.attempt() == 1 {
                    gate.notify_one();
                    std::future::pending().await
                } else {
                    Outcome::Retry
                }
            }
        };
        let task = if external {
            Task::external(KEY, RETRY, handler)
        } else {
            Task::idempotent(KEY, RETRY, handler)
        };
        let plan = project(&dir, task).await?;
        let app = plan.start().await?;
        let tasks = app.tasks();
        assert_eq!(tasks.schedule_due().await?, 1);
        {
            let work = tasks.run_one();
            tokio::pin!(work);
            tokio::select! {
                _ = started.notified() => {}
                result = &mut work => panic!("handler was not suspended: {result:?}"),
            }
            // A blocked handler holds no connection, even in this one-slot pool.
            assert!(!tasks.run_one().await?);
        }
        let record = tasks.list().await?.pop().unwrap();
        assert_eq!(record.state, State::Running);
        assert!(tasks.stop(&record).await.is_err());
        app.close().await;
        let app = plan.start().await?;
        let tasks = app.tasks();
        assert!(!tasks.run_one().await?);
        let id = &record.id;
        due(&app, id).await?;
        let backlog = tasks.backlog().await?;
        assert_eq!((backlog.running, backlog.expired), (1, 1));
        assert!(tasks.run_one().await?);
        let recovered = tasks.get(id).await?;
        assert_eq!(recovered.attempts, 1);
        assert!(!tasks.run_one().await?);
        assert_eq!(tasks.history(id).await?.last().unwrap().reason, "expired");
        if external {
            assert_eq!(recovered.state, State::Unknown);
            assert_eq!(tasks.backlog().await?.unknown, 1);
            assert!(
                TaskCommand::parse(&["replay", id, "2"])?
                    .run(&tasks, std::io::sink())
                    .await
                    .is_err()
            );
            assert!(matches!(
                TaskCommand::parse(&["resolve", id, "1", "delivered"])?
                    .run(&tasks, std::io::sink())
                    .await,
                Err(Error::StaleVersion)
            ));
            TaskCommand::parse(&["resolve", id, "2", "delivered"])?
                .run(&tasks, std::io::sink())
                .await?;
            assert_eq!(tasks.get(id).await?.state, State::Done);
        } else {
            assert_eq!(recovered.state, State::Queued);
            assert!(recovered.ready_at >= recovered.created_at + 20);
            due(&app, id).await?;
            assert!(tasks.run_one().await?);
            let retry = tasks.get(id).await?;
            assert_eq!(retry.state, State::Queued);
            assert!(retry.ready_at >= retry.created_at + 30);
            due(&app, id).await?;
            assert!(tasks.run_one().await?);
            let stopped = tasks.get(id).await?;
            assert_eq!(stopped.attempts, 3);
            assert_eq!(stopped.state, State::Stopped);
            assert_eq!(
                tasks.history(id).await?.last().unwrap().reason,
                "retry_exhausted"
            );
        }
        app.close().await;
    }
    Ok(())
}

#[tokio::test]
async fn late_finish_cannot_replace_reconciliation_and_shutdown_drains_active_work() -> Result<()> {
    for expire in [true, false] {
        let dir = tempfile::tempdir()?;
        let started = Arc::new(Notify::new());
        let finish = Arc::new(Notify::new());
        let stop = Notify::new();
        let (gate, release) = (started.clone(), finish.clone());
        let task = Task::external(KEY, RETRY, move |_| {
            let (gate, release) = (gate.clone(), release.clone());
            async move {
                gate.notify_one();
                release.notified().await;
                Outcome::Done
            }
        });
        let app = project(&dir, task).await?.start().await?;
        let tasks = app.tasks();
        let worker = tasks.run_until(stop.notified());
        tokio::pin!(worker);
        tokio::select! {
            _ = started.notified() => {}
            _ = &mut worker => panic!("worker exited before shutdown"),
        }
        let id = tasks.list().await?.pop().unwrap().id;
        if expire {
            due(&app, &id).await?;
            assert!(tasks.run_one().await?);
            tasks
                .resolve(&tasks.get(&id).await?, Resolution::NotDelivered)
                .await?;
        }
        stop.notify_one();
        finish.notify_one();
        worker.await;
        assert_eq!(
            tasks.get(&id).await?.state,
            if expire { State::Stopped } else { State::Done }
        );
        app.close().await;
    }
    Ok(())
}
