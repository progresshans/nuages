//! A transition is defined once. Each exposed route resolves to that same
//! policy action, including when only a subset is enabled on the admin.
use std::collections::{BTreeMap, BTreeSet};

use super::{
    Action, Admin, Context, Operation, Policy, Resource, presentation::Layout, read::Visible,
};
use crate::{Error, Result, data::RecordKey};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(super) struct Batch {
    pub action: Action,
    pub atomic: bool,
}

impl<M> Admin<M> {
    pub(super) fn route(&self, bulk: bool, op: &Operation<M>) -> String {
        let (name, count) = if bulk {
            ("bulk", self.bulk.len())
        } else {
            ("action", self.actions.len())
        };
        if count > 1 {
            format!("{name}_{}", op.slug)
        } else {
            name.into()
        }
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn operation(&self, action: Action) -> Result<&Operation<M>> {
        self.transitions
            .iter()
            .find(|op| op.action == action)
            .ok_or_else(|| {
                Error::Schema(format!(
                    "{}: unregistered action {}",
                    self.name,
                    action.name()
                ))
            })
    }

    pub(super) fn validate_actions(&self) -> Result<()> {
        let fail = |reason: &str| Error::Schema(format!("{}: {reason}", self.name));
        let mut names = BTreeSet::new();
        let mut slugs = BTreeSet::new();
        for op in &self.transitions {
            let name = op.action.name();
            #[cfg(feature = "files")]
            if !self.attachments.is_empty() && matches!(name, "files.set" | "files.remove") {
                return Err(fail("this action name is reserved for attachment audits"));
            }
            if !matches!(op.action, Action::Named(_))
                || name.trim().is_empty()
                || matches!(
                    name,
                    "create" | "edit" | "delete" | "cover.set" | "cover.remove"
                )
                || op.slug.is_empty()
                || !op
                    .slug
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                || !names.insert(name)
                || !slugs.insert(op.slug)
            {
                return Err(fail("named actions need distinct names and URL slugs"));
            }
        }
        let check = |items: &[Action]| -> Result<()> {
            let mut seen = BTreeSet::new();
            for &action in items {
                self.operation(action)?;
                if !seen.insert(action.name()) {
                    return Err(fail("duplicate registration for an action"));
                }
            }
            Ok(())
        };
        check(&self.notify)?;
        let mut tasks = BTreeSet::new();
        for &(action, key) in &self.tasks {
            self.operation(action)?;
            if !tasks.insert((action.name(), key.name)) {
                return Err(fail("duplicate task for an action"));
            }
        }
        if let Some(admin) = &self.admin {
            check(&admin.actions)?;
            let bulk = admin.bulk.iter().map(|b| b.action).collect::<Vec<_>>();
            check(&bulk)?;
            let assigned = admin
                .actions
                .iter()
                .chain(&bulk)
                .map(|a| a.name())
                .collect::<BTreeSet<_>>();
            for (&target, &label) in &admin.labels {
                if label.trim().is_empty()
                    || (target.is_empty() && assigned.len() != 1)
                    || (!target.is_empty() && !assigned.contains(target))
                {
                    return Err(fail(
                        "an action label needs text and a registered admin operation",
                    ));
                }
            }
            let mut named = BTreeMap::new();
            for &(action, label) in &admin.named_labels {
                let target = action.name();
                if label.trim().is_empty() || !assigned.contains(target) {
                    return Err(fail(
                        "an action label needs text and a registered admin operation",
                    ));
                }
                if named
                    .insert(target, label)
                    .is_some_and(|other| other != label)
                {
                    return Err(fail(&format!(
                        "conflicting labels for admin action {target}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn label(&self, op: &Operation<M>) -> Option<&'static str> {
        let admin = self.admin.as_ref()?;
        admin
            .named_labels
            .iter()
            .find_map(|&(action, label)| (action == op.action).then_some(label))
            .or_else(|| {
                admin
                    .labels
                    .get(op.action.name())
                    .or_else(|| admin.labels.get(""))
                    .copied()
            })
    }

    pub(super) fn action_label(&self, op: &Operation<M>) -> &'static str {
        self.label(op).unwrap_or(op.slug)
    }

    pub(super) fn publishing(&self, op: &Operation<M>) -> bool {
        self.presentation == Layout::Article && self.label(op).is_none() && op.slug == "publish"
    }

    pub(super) fn success_code(&self, op: &Operation<M>) -> &'static str {
        if self.publishing(op) {
            "published"
        } else {
            "completed"
        }
    }

    pub(super) fn action_controls(&self, ctx: &Context, model: &M, out: &mut Value) -> Result<()> {
        let Some(admin) = self.admin.as_ref().filter(|_| self.manages(ctx.actor())) else {
            return Ok(());
        };
        let actor = ctx.require_user()?;
        if admin
            .bulk
            .iter()
            .any(|batch| model.allows(actor, batch.action))
        {
            out["selectable"] = true.into();
        }
        let mut options = vec![];
        for &action in &admin.actions {
            if model.allows(actor, action) {
                let op = self.operation(action)?;
                let url = self.link(
                    ctx,
                    "admin",
                    &admin.route(false, op),
                    Some(model.id().object_id()),
                )?;
                options.push(json!({"url":url,"label":self.action_label(op),"publishing":self.publishing(op)}));
            }
        }
        if let Some(first) = options.first() {
            out["action_url"] = first["url"].clone();
            out["action_options"] = options.into();
        }
        Ok(())
    }

    pub(super) fn batch_controls(
        &self,
        ctx: &Context,
        rows: &[Visible<M>],
        layout: &mut Value,
    ) -> Result<()> {
        let Some(admin) = self.admin.as_ref().filter(|_| self.manages(ctx.actor())) else {
            return Ok(());
        };
        let actor = ctx.require_user()?;
        let mut options = vec![];
        for batch in &admin.bulk {
            if rows.iter().any(|item| item.row.allows(actor, batch.action)) {
                let op = self.operation(batch.action)?;
                let url = self.link(ctx, "admin", &admin.route(true, op), None)?;
                options.push(json!({"url":url,"label":self.action_label(op),"publishing":self.publishing(op),"atomic":batch.atomic}));
            }
        }
        if let Some(first) = options.first() {
            layout["urls"]["bulk"] = first["url"].clone();
            layout["bulk_options"] = options.into();
        }
        Ok(())
    }
}
