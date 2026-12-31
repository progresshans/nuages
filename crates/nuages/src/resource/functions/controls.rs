use super::Callback;
use crate::{
    Context, Error, Result,
    auth::Actor,
    data::RecordKey,
    resource::{Action, Policy, Resource, read::Visible},
};
use serde_json::{Value, json};

impl Callback {
    pub(in crate::resource) fn route(&self, detail: bool) -> String {
        format!(
            "run_{}_{}",
            if detail { "record" } else { "selected" },
            self.slug
        )
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(in crate::resource) fn callback_access(&self, actor: &Actor, cb: &Callback) -> bool {
        let allowed = if cb.writable {
            self.manages(Some(actor))
        } else {
            self.admin_allows(Some(actor))
        };
        allowed && (cb.permit)(actor)
    }

    pub(in crate::resource) fn callback_row(
        &self,
        actor: &Actor,
        cb: &Callback,
        row: &M,
        fields: &crate::FieldAccess<M>,
    ) -> bool {
        // Links already identify staff records even if their key is not a
        // list column. Never make that implicit for a masked key or version.
        M::field("id").is_ok_and(|key| fields.permits(key) && self.readable(key))
            && Self::revision().is_none_or(|rev| self.readable(rev) && fields.permits(rev))
            && (!cb.writable || row.allows(actor, Action::Edit))
    }

    pub(in crate::resource) fn callback_checkbox(
        &self,
        ctx: &Context,
        row: &Visible<M>,
        item: &mut Value,
    ) -> Result<()> {
        let actor = ctx.require_user()?;
        if self.callbacks().iter().any(|cb| {
            cb.list
                && self.callback_access(actor, cb)
                && self.callback_row(actor, cb, &row.row, &row.access)
        }) {
            item["selectable"] = true.into();
        }
        Ok(())
    }

    pub(in crate::resource) fn callback_buttons(
        &self,
        ctx: &Context,
        row: &Visible<M>,
        item: &mut Value,
    ) -> Result<()> {
        let actor = ctx.require_user()?;
        let mut buttons = vec![];
        for cb in self.callbacks().iter().filter(|cb| cb.detail) {
            if self.callback_access(actor, cb)
                && self.callback_row(actor, cb, &row.row, &row.access)
            {
                let url = self.link(
                    ctx,
                    "admin",
                    &cb.route(true),
                    Some(row.row.id().object_id()),
                )?;
                buttons.push(json!({"url":url, "label":cb.label, "publishing":false}));
            }
        }
        if !buttons.is_empty() {
            item["staff_buttons"] = buttons.into();
        }
        Ok(())
    }

    pub(in crate::resource) fn callback_menu(
        &self,
        ctx: &Context,
        rows: &[Visible<M>],
        layout: &mut Value,
    ) -> Result<()> {
        let actor = ctx.require_user()?;
        for cb in self.callbacks().iter().filter(|cb| cb.list) {
            if self.callback_access(actor, cb)
                && rows
                    .iter()
                    .any(|row| self.callback_row(actor, cb, &row.row, &row.access))
            {
                let url = self.listing_link(ctx, &cb.route(false))?;
                if layout["bulk_options"].is_null() {
                    layout["urls"]["bulk"] = url.clone().into();
                    layout["bulk_options"] = json!([]);
                }
                layout["bulk_options"].as_array_mut().ok_or(Error::Internal)?.push(
                    json!({"url":url,"label":cb.label,"publishing":false,"atomic":cb.writable,"across":cb.across})
                );
            }
        }
        Ok(())
    }
}
