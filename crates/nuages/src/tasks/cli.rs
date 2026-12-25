use super::{Resolution, Tasks};
use crate::{Error, Result, UuidKey};

impl Tasks {
    pub(crate) async fn manage(&self, args: &[&str]) -> Result<()> {
        if !self.0.tasks.enabled() {
            return Err(Error::Schema("no task handlers registered".into()));
        }
        match args {
            ["worker"] => self.run_until(crate::app::shutdown()).await,
            ["run"] => {
                let scheduled = self.schedule_due().await?;
                let mut processed = 0_u64;
                while self.run_one().await? {
                    processed += 1;
                }
                println!(
                    "Scheduled {scheduled} task(s). Processed {processed} attempt(s) or recoveries."
                );
            }
            ["list"] => {
                // A request id is enough to correlate an operation with its
                // audit. Do not print task input, recipient or provider data.
                for record in self.list().await? {
                    println!(
                        "{}",
                        serde_json::json!({
                            "id": record.id, "generation": record.generation,
                            "name": record.name, "version": record.version,
                            "state": record.state.label(), "attempts": record.attempts,
                            "ready_at": record.ready_at, "request_id": record.request_id,
                        })
                    );
                }
            }
            ["history", id] => {
                let id = id.parse::<UuidKey<()>>()?.to_string();
                self.get(&id).await?;
                for change in self.history(&id).await? {
                    println!(
                        "{}",
                        serde_json::json!({
                            "state": change.state.label(), "reason": change.reason, "at": change.changed_at,
                        })
                    );
                }
            }
            [operation @ ("stop" | "replay"), id, generation]
            | [
                operation @ "resolve",
                id,
                generation,
                "delivered" | "not-delivered",
            ] => {
                let id = id.parse::<UuidKey<()>>()?.to_string();
                let generation = generation
                    .parse::<i64>()
                    .map_err(|_| Error::Invalid("task generation"))?;
                let record = self.get(&id).await?;
                if record.generation != generation {
                    return Err(Error::StaleVersion);
                }
                match *operation {
                    "stop" => self.stop(&record).await?,
                    "replay" => self.replay(&record).await?,
                    _ => {
                        let verified = if args[3] == "delivered" {
                            Resolution::Delivered
                        } else {
                            Resolution::NotDelivered
                        };
                        self.resolve(&record, verified).await?;
                    }
                }
                println!("Task state updated.");
            }
            _ => return Err(Error::Invalid("unknown tasks command. See --help")),
        }
        Ok(())
    }
}
