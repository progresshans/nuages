use super::{Action, Policy, Resource};
use crate::{
    Error, Result,
    auth::Actor,
    data::{RecordKey, Transaction},
    tasks::{ResourceReader, TaskContext, TaskInput, TaskKey},
};
use futures_util::future::BoxFuture;
use std::any::Any;

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Queue a versioned task in the same transaction as a named action.
    /// Independent of [Self::notify], which creates a local notification.
    pub fn enqueue(mut self, action: Action, task: TaskKey) -> Self {
        self.tasks.push((action, task));
        self
    }
}

impl<M: Policy<Site>, Site: 'static> ResourceReader for Resource<M, Site> {
    fn bindings(&self) -> &[(Action, TaskKey)] {
        &self.tasks
    }

    fn table(&self) -> &'static str {
        M::TABLE
    }

    fn read<'a>(
        &'a self,
        tx: &'a mut Transaction,
        actor: &'a mut Actor,
        ctx: &'a TaskContext,
    ) -> BoxFuture<'a, Result<Box<dyn Any + Send>>> {
        Box::pin(async move {
            let TaskInput::Resource {
                action,
                object,
                revision,
                ..
            } = ctx.input()
            else {
                return Err(Error::Forbidden);
            };
            // The binding may have advanced to a newer input version, while
            // an earlier handler is still draining committed work.
            if !self
                .tasks
                .iter()
                .any(|(op, key)| op.name() == action && key.name == ctx.key().name)
            {
                return Err(Error::Forbidden);
            }
            match (&self.organization, ctx.organization()) {
                (None, None) => {}
                (Some(organization), Some((table, key))) => {
                    organization.admit(tx, actor, &key.to_string()).await?;
                    if tx.organization() != Some((table, key)) {
                        return Err(Error::Forbidden);
                    }
                }
                _ => return Err(Error::Forbidden),
            }
            let id = M::Id::from_object_id(*object)?;
            let row = self
                .key_query(Some(actor))?
                .get_on(tx.connection_mut(), id)
                .await?;
            if row.revision().map(|v| v.get()) != Some(*revision) {
                return Err(Error::StaleVersion);
            }
            // A typed value cannot mask policy-hidden columns. Do not hand
            // out a partially forbidden record to an application handler.
            if !Self::access(Some(actor), Some(&row)).hidden.is_empty() {
                return Err(Error::Forbidden);
            }
            if let Some(cb) = self.callbacks().iter().find(|cb| cb.slug == action) {
                let fields = Self::access(Some(actor), Some(&row));
                if !self.callback_access(actor, cb) || !self.callback_row(actor, cb, &row, &fields)
                {
                    return Err(Error::Forbidden);
                }
            }
            let row = Box::new(row) as Box<dyn Any + Send>;
            if let Some(owner) = &self.standalone {
                (owner.task_row)(row)
            } else {
                Ok(row)
            }
        })
    }
}
