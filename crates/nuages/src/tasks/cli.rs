//! Parse local operator commands before starting a project. The queue
//! remains responsible for leases, generation checks and durable effects.
use super::{Resolution, State, TaskQuery, Tasks};
use crate::{Error, Result, UuidKey};
use serde_json::json;
use std::io::Write;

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

pub(crate) struct TaskCommand<'a>(Action<'a>);

enum Action<'a> {
    Backlog,
    Run,
    List,
    Page(TaskQuery<'a>, u32),
    History(String),
    Change {
        id: String,
        generation: i64,
        operation: Change,
    },
}

enum Change {
    Stop,
    Replay,
    Resolve(Resolution),
}

impl<'a> TaskCommand<'a> {
    pub(crate) fn parse(args: &[&'a str]) -> Result<Self> {
        let action = match args {
            ["backlog"] => Action::Backlog,
            ["run"] => Action::Run,
            ["list"] => Action::List,
            ["list", options @ ..] => {
                let (query, size) = filters(options)?;
                if size == 0 {
                    return Err(Error::Invalid("use a positive task page size"));
                }
                let _ = query.position()?;
                Action::Page(query, size)
            }
            ["history", id] => Action::History(id.parse::<UuidKey<()>>()?.to_string()),
            [op @ ("stop" | "replay"), id, generation]
            | [
                op @ "resolve",
                id,
                generation,
                "delivered" | "not-delivered",
            ] => {
                let id = id.parse::<UuidKey<()>>()?.to_string();
                let generation = generation
                    .parse::<i64>()
                    .ok()
                    .filter(|n| *n >= 0)
                    .ok_or(Error::Invalid("expected the generation from tasks list"))?;
                let operation = match *op {
                    "stop" => Change::Stop,
                    "replay" => Change::Replay,
                    _ if args.last() == Some(&"delivered") => {
                        Change::Resolve(Resolution::Delivered)
                    }
                    _ => Change::Resolve(Resolution::NotDelivered),
                };
                Action::Change {
                    id,
                    generation,
                    operation,
                }
            }
            ["resolve", ..] => {
                return Err(Error::Invalid(
                    "use tasks resolve <id> <generation> delivered|not-delivered after checking the provider receipt",
                ));
            }
            _ => return Err(Error::Invalid("unknown tasks command. See tasks --help")),
        };
        Ok(Self(action))
    }

    /// Unfiltered listings stream one row at a time to the caller's writer.
    /// Never print a task payload or copy the whole queue into a report.
    pub(crate) async fn run(self, tasks: &Tasks, mut output: impl Write) -> Result<()> {
        if !tasks.0.tasks.enabled() {
            return Err(Error::Schema("no task handlers registered".into()));
        }
        match self.0 {
            Action::Backlog => writeln!(
                output,
                "{}",
                serde_json::to_string(&tasks.backlog().await?)?
            )?,
            Action::Run => {
                let scheduled = tasks.schedule_due().await?;
                let mut processed = 0_u64;
                while tasks.run_one().await? {
                    processed += 1;
                }
                writeln!(
                    output,
                    "Scheduled {scheduled} task(s). Processed {processed} attempt(s) or recoveries."
                )?;
            }
            Action::List => {
                tasks
                    .visit_summaries(|record| {
                        let line = json!({
                            "id": record.id, "generation": record.generation,
                            "name": record.name, "version": record.version,
                            "state": record.state, "attempts": record.attempts,
                            "ready_at": record.ready_at, "request_id": record.request_id,
                        });
                        writeln!(output, "{line}")?;
                        Ok(())
                    })
                    .await?;
            }
            Action::Page(query, size) => {
                let page = tasks.page(query, size).await?;
                writeln!(output, "{}", json!({"items":page.items,"next":page.next}))?;
            }
            Action::History(id) => {
                tasks.get(&id).await?;
                for change in tasks.history(&id).await? {
                    writeln!(
                        output,
                        "{}",
                        json!({
                            "state":change.state.label(),"reason":change.reason,"at":change.changed_at,
                        })
                    )?;
                }
            }
            Action::Change {
                id,
                generation,
                operation,
            } => {
                let record = tasks.get(&id).await?;
                if record.generation != generation {
                    return Err(Error::StaleVersion);
                }
                match operation {
                    Change::Stop => tasks.stop(&record).await?,
                    Change::Replay => tasks.replay(&record).await?,
                    Change::Resolve(receipt) => tasks.resolve(&record, receipt).await?,
                }
                writeln!(output, "Task state updated.")?;
            }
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
