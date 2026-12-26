use super::{Resolution, State, TaskQuery, Tasks};
use crate::{Error, Result, UuidKey};

const PAGE_SIZE: u32 = 20;
pub(crate) const LIST_HELP: &str = "\
tasks list [--state queued|running|done|stopped|unknown]
           [--since <RFC3339>] [--until <RFC3339>] [--request-id <32 hex digits>]
           [--limit <positive rows>] [--after <cursor>]

Without options, print all task metadata as JSON Lines.
With options, print one JSON page (default 20 rows). Repeat the same filters
with --after <next> until next is null. Creation times include --since and
exclude --until. Supply an explicit UTC offset or Z for both times.";

fn filters<'a>(args: &[&'a str]) -> Result<(TaskQuery<'a>, u32)> {
    let mut query = TaskQuery::default();
    let mut size = None;
    for pair in args.chunks(2) {
        match *pair {
            ["--state", value] if query.state.is_none() => {
                query =
                    query.state(State::decode(value).map_err(|_| Error::Invalid("task state"))?);
            }
            ["--since", value] if query.since.is_none() => query = query.since(value.parse()?),
            ["--until", value] if query.until.is_none() => query = query.until(value.parse()?),
            ["--request-id", value] if query.request_id.is_none() => {
                query = query.request_id(value)
            }
            ["--after", value] if query.after.is_none() => query = query.after(value),
            ["--limit", value] if size.is_none() => {
                size = Some(
                    value
                        .parse()
                        .map_err(|_| Error::Invalid("task page size"))?,
                );
            }
            _ => {
                return Err(Error::Invalid(
                    "unknown, incomplete or repeated task list option",
                ));
            }
        }
    }
    Ok((query, size.unwrap_or(PAGE_SIZE)))
}

impl Tasks {
    pub(crate) async fn manage(&self, args: &[&str]) -> Result<()> {
        if !self.0.tasks.enabled() {
            return Err(Error::Schema("no task handlers registered".into()));
        }
        match args {
            ["backlog"] => {
                println!("{}", serde_json::to_string(&self.backlog().await?)?);
            }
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
                // Preserve the original JSON Lines fields.
                self.visit_summaries(|record| {
                    println!(
                        "{}",
                        serde_json::json!({
                            "id": record.id, "generation": record.generation,
                            "name": record.name, "version": record.version,
                            "state": record.state, "attempts": record.attempts,
                            "ready_at": record.ready_at, "request_id": record.request_id,
                        })
                    );
                })
                .await?;
            }
            ["list", args @ ..] => {
                let (query, size) = filters(args)?;
                let page = self.page(query, size).await?;
                println!(
                    "{}",
                    serde_json::json!({"items":page.items,"next":page.next})
                );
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

#[cfg(test)]
#[test]
fn parse_list_filters_once_and_reject_ambiguous_input() -> Result<()> {
    let (query, size) = filters(&[
        "--state",
        "unknown",
        "--since",
        "2026-12-01T12:00:00+09:00",
        "--until",
        "2026-12-02T03:00:00Z",
        "--request-id",
        "0123456789abcdef0123456789abcdef",
        "--after",
        "position",
        "--limit",
        "15",
    ])?;
    assert_eq!(query.state, Some(State::Unknown));
    assert_eq!(query.since, Some("2026-12-01T03:00:00Z".parse()?));
    assert_eq!(query.until, Some("2026-12-02T03:00:00Z".parse()?));
    assert_eq!(query.request_id, Some("0123456789abcdef0123456789abcdef"));
    assert_eq!(query.after, Some("position"));
    assert_eq!(size, 15);
    for args in [
        &["--state", "unknown", "--state", "done"][..],
        &["--state", "pending"],
        &["--since", "2026-12-01"],
        &["--until"],
        &["--limit", "-1"],
        &["--unknown", "value"],
    ] {
        assert!(filters(args).is_err());
    }
    Ok(())
}
