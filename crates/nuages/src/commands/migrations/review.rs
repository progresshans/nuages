//! Presentation only. The storage planner supplies candidates and diagnostics.
use crate::{
    Error,
    data::{AppMigration, MigrationChange, MigrationDecision, MigrationDraft, Migrations},
};

fn flags(app: Option<&AppMigration>) -> String {
    let Some(app) = app else { return String::new() };
    let (id, depends) = app.requested_scope();
    let mut flags = format!(" --app {} --name {}", id.app, id.name);
    for dependency in depends {
        flags.push_str(&format!(" --depends {dependency}"));
    }
    flags
}

// A schema error may concern history, an unknown app or an invalid edge.
// Offer a follow-up only if the same offline review can actually help.
// Re-read the history only on this error path. A valid write still runs once.
pub(super) fn suggest(files: &Migrations, app: Option<&AppMigration>, error: Error) -> Error {
    let Error::Schema(reason) = error else {
        return error;
    };
    let review = match app {
        Some(spec) => files.review_app_draft(spec),
        None => files.review_draft(),
    };
    if review.is_ok_and(|draft| draft.blocker.is_some()) {
        Error::Schema(format!(
            "{reason}. Inspect pending decisions with nuages migrations make --dry-run --review{}",
            flags(app)
        ))
    } else {
        Error::Schema(reason)
    }
}

pub(super) fn render(draft: &MigrationDraft, app: Option<&AppMigration>) -> String {
    let mut lines = Vec::new();
    if let Some(blocker) = &draft.blocker {
        lines.push(format!("Automatic migration blocked: {blocker}"));
    }
    for change in &draft.automatic {
        let label = match change {
            MigrationChange::AddModule { name } => format!("add module {name}"),
            MigrationChange::UpgradeModule { name, from, to } => {
                format!("upgrade module {name} v{from} to v{to}")
            }
            MigrationChange::CreateTable { model, table } => format!("create {model} ({table})"),
            MigrationChange::AddColumn { model, column } => format!("add {model}.{column}"),
            MigrationChange::AlterKey {
                model,
                columns,
                unique,
                add,
            } => {
                let kind = if *unique { "unique key" } else { "index" };
                format!("{} {kind} on {model}({})", action(*add), columns.join(", "))
            }
            MigrationChange::AlterConditionalUnique {
                model,
                columns,
                add,
                ..
            } => {
                format!(
                    "{} conditional unique key on {model}({})",
                    action(*add),
                    columns.join(", ")
                )
            }
            MigrationChange::AlterCheck { model, name, add } => {
                format!("{} check {model}.{name}", action(*add))
            }
            _ => format!("{change:?}"),
        };
        lines.push(format!("Automatic: {label}"));
    }
    if draft.decisions.iter().any(|decision| {
        matches!(
            decision,
            MigrationDecision::RenameModel { .. } | MigrationDecision::RenameColumn { .. }
        )
    }) {
        lines.push("Review each possible rename. No candidate is selected automatically.".into());
    }
    for decision in &draft.decisions {
        let line = match decision {
            MigrationDecision::RenameModel {
                from,
                to,
                from_table,
                to_table,
            } => format!(
                "--rename-model {from} {to}  (tables {from_table} to {to_table}, record separately)"
            ),
            MigrationDecision::RenameColumn { model, from, to } => {
                format!("--rename {model} {from} {to}  (preserve existing values)")
            }
            MigrationDecision::Widen {
                model,
                field,
                from,
                to,
            } => {
                let limit = to.map_or_else(|| "unlimited".into(), |n| n.to_string());
                format!("--widen {model} {field}  (max_len {from} to {limit})")
            }
            MigrationDecision::Fill {
                model,
                field,
                kind,
                minimum,
                max_len,
                has_default,
            } => {
                let mut note = "existing rows only".to_owned();
                if let Some(min) = minimum {
                    note.push_str(&format!(", minimum {min}"));
                }
                if let Some(max) = max_len {
                    note.push_str(&format!(", max_len {max}"));
                }
                if *has_default {
                    note.push_str(", declared default applies to future inserts");
                }
                format!("--fill {model} {field} <{}>  ({note})", kind.literal())
            }
            MigrationDecision::ManualModule { name, removed } => {
                let change = if *removed { "removal" } else { "replacement" };
                format!(
                    "module {name}: preserve its recorded definition and review the {change} separately"
                )
            }
            MigrationDecision::Manual {
                model,
                field,
                reason,
            } => {
                let name = field
                    .as_ref()
                    .map_or_else(|| model.clone(), |field| format!("{model}.{field}"));
                format!("{name}: {reason}")
            }
        };
        lines.push(format!("  {line}"));
    }
    if lines.is_empty() {
        return "No storage changes.".into();
    }
    lines.push(format!(
        "Next: nuages migrations make --dry-run{}",
        flags(app)
    ));
    if draft.blocker.is_some() {
        lines.push("Add the selected options and split unrelated changes as needed.".into());
    }
    lines.join("\n")
}

fn action(add: bool) -> &'static str {
    if add { "add" } else { "remove" }
}
