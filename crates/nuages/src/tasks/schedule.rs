use super::{Envelope, TaskInput, TaskKey, Tasks, valid_name};
use crate::{
    Date, Error, LocalTime, Result, UtcDateTime,
    db::{self, Dialect},
};
use sha2::{Digest, Sha256};

/// A daily slot follows the calendar in its declared IANA zone. Missing
/// local times are skipped. A repeated time runs at the earlier instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missed {
    /// Enqueue the oldest outstanding date, one per scheduler poll.
    All,
    /// Coalesce outstanding dates into just the latest eligible slot.
    Latest,
}

pub struct Schedule {
    pub(super) name: &'static str,
    pub(super) task: TaskKey,
    zone: &'static str,
    at: LocalTime,
    missed: Missed,
    start: Option<Date>,
}

impl Schedule {
    /// Start on the local date when a scheduler first observes this plan.
    /// A unique name identifies this calendar across processes and restarts.
    pub fn daily(
        name: &'static str,
        task: TaskKey,
        zone: &'static str,
        at: LocalTime,
        missed: Missed,
    ) -> Self {
        Self {
            name,
            task,
            zone,
            at,
            missed,
            start: None,
        }
    }

    /// Set the first eligible local date for a new schedule. Does not reset
    /// a cursor already recorded under this name.
    pub fn starting(mut self, date: Date) -> Self {
        self.start = Some(date);
        self
    }

    pub(super) fn validate(&self) -> Result<()> {
        if !valid_name(self.name) || self.at.raw() % 1_000_000 != 0 {
            return Err(Error::Schema(
                "a daily schedule needs a name and whole-second local time".into(),
            ));
        }
        UtcDateTime::from_raw(0)?.to_local(self.zone)?;
        Ok(())
    }

    fn slot(&self, next: i64, today: i64, now: UtcDateTime) -> Result<Option<(Date, UtcDateTime)>> {
        let mut dates = next..=today;
        while let Some(day) = match self.missed {
            Missed::All => dates.next(),
            Missed::Latest => dates.next_back(),
        } {
            let date = Date::from_raw(day)?;
            if let Some(due) = UtcDateTime::scheduled(date, self.at, self.zone)?
                && due <= now
            {
                return Ok(Some((date, due)));
            }
        }
        Ok(None)
    }

    async fn tick(&self, tasks: &Tasks, now: UtcDateTime) -> Result<bool> {
        let pool = &tasks.0.pool;
        let dialect = pool.dialect();
        let today = now.to_local(self.zone)?.0;
        let key = Sha256::digest(self.name.as_bytes());
        // A handler input upgrade continues the same sequence of calendar
        // dates. Never silently reinterpret a cursor in another zone.
        let definition = serde_json::to_string(&(self.name, self.task.name, self.zone, self.at))?;
        let select = "SELECT definition,next_day FROM nuages_task_schedule WHERE schedule_key=?";
        let previous = db::query_as::<(String, i64)>(select)
            .bind(key.as_slice())
            .fetch_optional(pool)
            .await?;
        if let Some((stored, next)) = &previous {
            if *stored != definition {
                return Err(Error::Conflict("schedule_changed"));
            }
            if self.slot(*next, today.raw(), now)?.is_none() {
                return Ok(false);
            }
        }
        let mut tx = pool.begin_write().await?;
        if previous.is_none() {
            let conflict = match dialect {
                Dialect::MySql => "ON DUPLICATE KEY UPDATE schedule_key=schedule_key",
                _ => "ON CONFLICT(schedule_key) DO NOTHING",
            };
            db::query(format!(
                "INSERT INTO nuages_task_schedule(schedule_key,definition,next_day)
                 VALUES(?,?,?) {conflict}"
            ))
            .bind(key.as_slice())
            .bind(&definition)
            .bind(self.start.unwrap_or(today).raw())
            .execute(&mut tx)
            .await?;
        }
        let (stored, next) =
            db::query_as::<(String, i64)>(format!("{select}{}", dialect.for_update()))
                .bind(key.as_slice())
                .fetch_one(&mut tx)
                .await?;
        if stored != definition {
            return Err(Error::Conflict("schedule_changed"));
        }
        let slot = self.slot(next, today.raw(), now)?;
        if let Some((date, due)) = slot {
            let input = TaskInput::Schedule {
                name: self.name.into(),
                date,
                due,
            };
            let payload = Envelope {
                input,
                request: None,
            };
            tasks
                .0
                .tasks
                .handler(self.task)?
                .insert(&mut tx, payload)
                .await?;
            let saved =
                db::query("UPDATE nuages_task_schedule SET next_day=? WHERE schedule_key=?")
                    .bind(date.raw() + 1)
                    .bind(key.as_slice())
                    .execute(&mut tx)
                    .await?;
            if saved.rows_affected() != 1 {
                return Err(Error::Storage);
            }
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(slot.is_some())
    }
}

impl Tasks {
    /// Check every registered schedule against the database clock. A cursor
    /// advances only with the corresponding committed task. An independent
    /// schedule continues to run if another one fails.
    pub async fn schedule_due(&self) -> Result<usize> {
        if self.0.metrics.draining() || self.0.tasks.schedules.is_empty() {
            return Ok(0);
        }
        let clock = self.0.pool.dialect().now();
        let seconds = db::query_scalar::<i64>(format!("SELECT {clock}"))
            .fetch_one(&self.0.pool)
            .await?;
        let now = UtcDateTime::from_raw(seconds.checked_mul(1_000_000).ok_or(Error::Storage)?)?;
        let mut count = 0;
        let mut failure = None;
        for plan in self.0.tasks.schedules.values() {
            if self.0.metrics.draining() {
                break;
            }
            match plan.tick(self, now).await {
                Ok(true) => count += 1,
                Ok(false) => {}
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        failure.map_or(Ok(count), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_dates_skip_gaps_use_the_first_fold_and_respect_the_missed_policy() -> Result<()> {
        let slot = |at: &str, missed, from: &str, now: &str| -> Result<Option<UtcDateTime>> {
            let plan = Schedule::daily(
                "local",
                TaskKey::new("report", 1),
                "America/New_York",
                at.parse()?,
                missed,
            );
            let now = now.parse::<UtcDateTime>()?;
            let today = now.to_local(plan.zone)?.0;
            Ok(plan
                .slot(from.parse::<Date>()?.raw(), today.raw(), now)?
                .map(|(_, due)| due))
        };
        assert_eq!(
            slot("02:30", Missed::All, "2024-03-10", "2024-03-10T08:00:00Z")?,
            None
        );
        assert_eq!(
            slot("02:30", Missed::All, "2024-03-10", "2024-03-13T08:00:00Z")?,
            Some("2024-03-11T06:30:00Z".parse()?)
        );
        assert_eq!(
            slot(
                "02:30",
                Missed::Latest,
                "2024-03-08",
                "2024-03-11T06:00:00Z"
            )?,
            Some("2024-03-09T07:30:00Z".parse()?)
        );
        assert_eq!(
            slot("01:30", Missed::All, "2024-11-03", "2024-11-03T06:31:00Z")?,
            Some("2024-11-03T05:30:00Z".parse()?)
        );
        assert_eq!(
            slot("01:30", Missed::All, "2024-11-04", "2024-11-03T06:31:00Z")?,
            None
        );
        Ok(())
    }
}
