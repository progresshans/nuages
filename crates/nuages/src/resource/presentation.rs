//! Presentation choices are explicit. A model with a similar field name
//! does not opt into publishing, its labels, or its status aggregation.
use super::{Context, Field, Filter, Kind, Policy, Resource};
use crate::{Error, Result, db::Conn};
use serde_json::{Value, json};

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
            layout["draft_count"] = query
                .permitted_count(db, |row| Self::access(ctx.actor(), Some(row)).permits(flag))
                .await?
                .into();
        }
        Ok(())
    }
}
