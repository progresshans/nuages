//! Presentation choices are explicit. A model with a similar field name
//! does not opt into publishing, its labels, or its status aggregation.
use super::{Context, Field, Filter, Kind, Policy, Resource};
use crate::{Error, Result, db::Conn};
use serde_json::{Value, json};

/// The two branches are kept disjoint even when a column is literally
/// named "cover", "actions" or "edit_url". Only the renderer writes controls.
pub(super) struct Row {
    record: Value,
    pub(super) controls: Value,
    admin: bool,
}

impl Row {
    pub(super) fn new(record: Value, controls: Value, admin: bool) -> Self {
        Self {
            record,
            controls,
            admin,
        }
    }

    /// Older templates use a flat article or items array. Never let a
    /// value create a control, even when its real action is unavailable.
    fn legacy(&self) -> Value {
        let mut old = self.controls.clone();
        if !self.admin
            && let Some(fields) = self.record.as_object()
        {
            for (name, value) in fields {
                if !matches!(
                    name.as_str(),
                    "action_url"
                        | "action_options"
                        | "edit_url"
                        | "delete_url"
                        | "detail_url"
                        | "history_url"
                        | "cover_url"
                        | "cover_delete_url"
                        | "cover"
                        | "selectable"
                        | "version"
                        | "display_label"
                        | "display_fields"
                        | "can_edit"
                        | "can_delete"
                ) {
                    old[name] = value.clone();
                }
            }
        }
        old
    }

    pub(super) fn split(self) -> (Value, Value) {
        let legacy = self.legacy();
        let mut view = json!({"links":{}, "media":{}, "actions":[], "fields":[]});
        view["record"] = self.record;
        if let Value::Object(controls) = self.controls {
            for (key, value) in controls {
                match key.as_str() {
                    "action_options" => view["actions"] = value,
                    "display_fields" => view["fields"] = value,
                    "display_label" => view["caption"] = value,
                    "cover" => view["media"]["cover"] = value,
                    "version" => view["revision"] = value,
                    "selectable" => view["selectable"] = value,
                    "id" => view["key"] = value,
                    "action_url" => {}
                    _ => {
                        if let Some(name) = key.strip_suffix("_url") {
                            view["links"][name] = value;
                        }
                    }
                }
            }
        }
        (legacy, view)
    }

    pub(super) fn detail(self, layout: &mut Value) {
        let (legacy, view) = self.split();
        layout["article"] = legacy;
        if let Value::Object(values) = view {
            for (name, value) in values {
                layout[name] = value;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Fields,
    Article,
}

impl Layout {
    pub(super) fn caption(self, projected: &Value, admin: bool) -> Option<Value> {
        if admin || self == Self::Fields {
            return None;
        }
        Some(projected.get("title").cloned().unwrap_or_default())
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Use the editorial template for a model with readable title and
    /// content fields. Generic resources render the selected fields instead.
    pub fn article_layout(mut self) -> Self {
        self.presentation = Layout::Article;
        self
    }

    pub(super) fn validate_presentation(&self) -> Result<()> {
        if self.presentation == Layout::Article
            && !["title", "content"].iter().all(|n| {
                M::field(n).is_ok_and(|f| {
                    f.kind == Kind::Text && self.readable(f) && self.rules.name(f) == f.name
                })
            })
        {
            return Err(Error::Schema(format!(
                "{}: article layout needs readable title and content fields",
                self.name
            )));
        }
        Ok(())
    }

    pub(super) fn present_actions(&self, layout: &mut Value) {
        layout["generic"] = json!(self.presentation == Layout::Fields);
        if self.transitions.len() == 1 {
            let op = &self.transitions[0];
            layout["action_label"] = json!(self.action_label(op));
            layout["publishing"] = self.publishing(op).into();
        }
    }

    pub(super) async fn present_summary(
        &self,
        layout: &mut Value,
        ctx: &Context,
        flag: &Field,
        db: &mut Conn,
    ) -> Result<()> {
        if self.presentation == Layout::Article && flag.name == "published" {
            let query = self
                .query(ctx.actor())?
                .filter(Filter::eq(flag, json!(false))?);
            // present_listing only returns actor-visible filters.
            let count = if let Some(rule) =
                super::mask::rule::<M, Site>().filter(|_| super::mask::affects::<M, Site>(flag))
            {
                let base = M::fields(ctx.actor());
                query
                    .permitted_count(db, |row| {
                        base.with_row(row, ctx.actor(), rule).permits(flag)
                    })
                    .await?
            } else {
                query.count(db).await?
            };
            layout["draft_count"] = count.into();
        }
        Ok(())
    }
}
