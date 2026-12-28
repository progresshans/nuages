use crate::{Backfill, Error, ObjectId, Result};
// The CLI prints no connection details or copied values. A cursor is
// exclusive and never implies that earlier keys have been reconciled.
pub(in crate::commands) fn request<'a>(
    model: &str,
    fields: &'a [&'a str],
) -> Result<(crate::Backfill, &'a [&'a str])> {
    let (request, options) = match fields {
        ["--sum", left, right, to, rest @ ..] => {
            (Backfill::named_sum(model, left, right, to), rest)
        }
        ["--product", left, right, to, rest @ ..] => {
            (Backfill::named_product(model, left, right, to), rest)
        }
        [from, to, rest @ ..] if !from.starts_with('-') => (Backfill::named(model, from, to), rest),
        _ => {
            return Err(Error::Invalid(
                "expected backfill source and destination fields",
            ));
        }
    };
    Ok((request, options))
}

fn backfill_progress(output: &mut serde_json::Value, status: crate::BackfillProgress) {
    output["total"] = status.total.into();
    output["matched"] = status.matched.into();
    output["pending"] = status.pending.into();
    output["mismatched"] = status.mismatched.into();
    output["first_mismatch"] = serde_json::json!(status.first_mismatch);
    output["complete"] = status.is_complete().into();
}

pub(in crate::commands) enum Action<'a> {
    Plan,
    Status,
    Step {
        expected: &'a str,
        limit: u32,
        after: Option<ObjectId>,
    },
    Resume {
        expected: &'a str,
        limit: u32,
        name: &'a str,
    },
}

impl<'a> Action<'a> {
    pub(in crate::commands) fn parse(op: &str, args: &[&'a str]) -> Result<Self> {
        let limit = |value: &str| {
            value
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or(Error::Invalid(
                    "expected a positive --limit for migrations backfill",
                ))
        };
        Ok(match (op, args) {
            ("plan", []) => Self::Plan,
            ("status", []) => Self::Status,
            ("step", ["--plan", expected, "--limit", n]) => Self::Step {
                expected,
                limit: limit(n)?,
                after: None,
            },
            ("step", ["--plan", expected, "--limit", n, "--after", key]) => Self::Step {
                expected,
                limit: limit(n)?,
                after: Some(key.parse()?),
            },
            (
                "resume",
                ["--plan", expected, "--checkpoint", name, "--limit", n]
                | ["--plan", expected, "--limit", n, "--checkpoint", name],
            ) => Self::Resume {
                expected,
                limit: limit(n)?,
                name,
            },
            _ => {
                return Err(Error::Invalid(
                    "use migrations backfill plan or status, or step or resume with --plan and --limit. Only resume requires --checkpoint",
                ));
            }
        })
    }

    pub(in crate::commands) async fn run(
        self,
        project: &crate::Project,
        request: &Backfill,
    ) -> Result<serde_json::Value> {
        let plan = project.backfill(request)?;
        let mut output = serde_json::json!({"plan":plan.fingerprint(),"version":plan.version(),"migration":plan.migration_id()});
        if let Self::Step { expected, .. } | Self::Resume { expected, .. } = &self
            && *expected != plan.fingerprint()
        {
            return Err(Error::Schema(
                "backfill plan changed. Review the new plan before continuing".into(),
            ));
        }
        let step = match self {
            Self::Plan => return Ok(output),
            Self::Status => {
                backfill_progress(&mut output, project.backfill_progress(&plan).await?);
                return Ok(output);
            }
            Self::Step { limit, after, .. } => project.backfill_step(&plan, after, limit).await?,
            Self::Resume { limit, name, .. } => {
                let resumed = project.backfill_resume(&plan, name, limit).await?;
                output["checkpoint"] = name.into();
                output["pass"] = resumed.pass.into();
                output["complete"] = resumed.is_complete().into();
                if let Some(status) = resumed.progress {
                    backfill_progress(&mut output, status);
                }
                resumed.step
            }
        };
        output["scanned"] = step.scanned.into();
        output["filled"] = step.filled.into();
        output["next"] = serde_json::json!(step.next);
        Ok(output)
    }
}
