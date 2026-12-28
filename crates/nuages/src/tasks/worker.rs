use super::{Outcome, State, Task, TaskContext, TaskRecord, Tasks};
use crate::{Error, Result};
use futures_util::FutureExt;
use std::{panic::AssertUnwindSafe, time::Duration};

impl Task {
    fn interrupted(&self) -> Outcome {
        if self.external {
            Outcome::Unknown
        } else {
            Outcome::Retry
        }
    }
}

impl Tasks {
    /// Claim and execute at most one due task, or recover one abandoned
    /// claim. Returns false when idle or when another worker won the race.
    /// No connection is checked out while calling application code.
    pub async fn run_one(&self) -> Result<bool> {
        if self.0.metrics.draining() {
            return Ok(false);
        }
        let Some(entry) = self.0.tasks.due(&self.0.pool).await? else {
            return Ok(false);
        };
        if self.0.metrics.draining() {
            return Ok(false);
        }
        let mut record = entry.record;
        let task = self
            .0
            .tasks
            .handlers
            .values()
            .find(|t| t.key.name == record.name && t.key.version == record.version)
            .ok_or(Error::Storage)?;
        if task.route()? != entry.route {
            return Err(Error::Storage);
        }
        if record.state == State::Running {
            return match self
                .finish(&record, task, task.interrupted(), "expired")
                .await
            {
                Err(Error::StaleVersion) => Ok(false),
                result => result.map(|()| true),
            };
        }
        let attempt = record.attempts.checked_add(1).ok_or(Error::Storage)?;
        // Database time is truncated to seconds. Include the fractional
        // second so the lease cannot expire before a full timeout elapses.
        let lease = task.timeout.as_secs() as i64 + 1;
        // Start the local clock before claiming. A slow commit must never
        // let a resumed worker start delivery under an already expired lease.
        let deadline = tokio::time::Instant::now()
            .checked_add(task.timeout)
            .ok_or(Error::Invalid("task timeout"))?;
        match self
            .change(
                &record,
                State::Queued,
                State::Running,
                attempt,
                lease,
                "claimed",
            )
            .await
        {
            Err(Error::StaleVersion) => return Ok(false),
            result => result?,
        }
        record.generation += 1;
        record.state = State::Running;
        record.attempts = attempt;
        if tokio::time::Instant::now() >= deadline {
            self.finish(&record, task, Outcome::Retry, "claim_timeout")
                .await?;
            return Ok(true);
        }
        let ctx = TaskContext::new(self.0.clone(), task.key, &record, entry.request);
        let call =
            AssertUnwindSafe(ctx.frame().bind(async { (task.handler)(ctx).await })).catch_unwind();
        let (outcome, reason) = match tokio::time::timeout_at(deadline, call).await {
            Ok(Ok(outcome)) => (outcome, "handler"),
            Ok(Err(_)) => (task.interrupted(), "panic"),
            Err(_) => (task.interrupted(), "timeout"),
        };
        self.finish(&record, task, outcome, reason).await?;
        Ok(true)
    }

    async fn finish(
        &self,
        record: &TaskRecord,
        task: &Task,
        outcome: Outcome,
        reason: &'static str,
    ) -> Result<()> {
        let (next, delay, reason) = match outcome {
            Outcome::Done => (State::Done, 0, reason),
            Outcome::Stop => (State::Stopped, 0, reason),
            Outcome::Unknown => (State::Unknown, 0, reason),
            Outcome::Retry => match task.retry.delay(record.attempts) {
                Some(delay) => (State::Queued, delay, reason),
                None => (State::Stopped, 0, "retry_exhausted"),
            },
        };
        self.change(record, State::Running, next, record.attempts, delay, reason)
            .await?;
        // Only generated correlation IDs, a fixed state and a reason code.
        // Do not log targets, request data, handler output or job references.
        if next != State::Done {
            tracing::warn!(
                task_id = %record.id,
                request_id = record.request_id.as_deref(),
                attempt = record.attempts,
                status = next.label(),
                reason,
                "task delivery incomplete"
            );
        }
        Ok(())
    }

    /// Drive the scheduler and worker until signalled. Finish an in-flight
    /// attempt before returning. Dropping this future instead simulates a
    /// worker crash, with recovery after the claim expires.
    pub async fn run_until(&self, stop: impl Future<Output = ()>) {
        tokio::pin!(stop);
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut busy = false;
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => return,
                _ = tick.tick() => {
                    if let Err(error) = self.schedule_due().await {
                        tracing::warn!(code = error.code(), "task scheduling deferred");
                    }
                    // A shutdown requested while scheduling takes priority
                    // over starting another delivery.
                    busy = true;
                    tick.reset();
                    continue;
                },
                _ = std::future::ready(()), if busy => {}
            }
            busy = match self.run_one().await {
                Ok(worked) => worked,
                Err(error) => {
                    tracing::warn!(code = error.code(), "task processing deferred");
                    false
                }
            };
        }
    }
}
