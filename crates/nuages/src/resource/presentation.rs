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
        if let Some(admin) = &self.admin
            && let Some(label) = admin.action_label
            && (label.trim().is_empty() || (admin.bulk.is_none() && admin.action.is_none()))
        {
            return Err(Error::Schema(format!(
                "{}: an action label needs text and a registered admin operation",
                self.name
            )));
        }
        Ok(())
    }

    fn publishing(&self) -> bool {
        self.presentation == Layout::Article
            && self
                .admin
                .as_ref()
                .is_none_or(|cfg| cfg.action_label.is_none())
            && self
                .transition
                .as_ref()
                .is_some_and(|op| op.slug == "publish")
    }

    pub(super) fn present_actions(&self, layout: &mut Value) {
        let label = self.admin.as_ref().and_then(|cfg| cfg.action_label);
        layout["generic"] = json!(self.presentation == Layout::Fields);
        layout["publishing"] = json!(self.publishing());
        layout["action_label"] =
            json!(label.or_else(|| self.transition.as_ref().map(|op| op.slug)));
    }

    pub(super) fn success_code(&self) -> &'static str {
        if self.publishing() {
            "published"
        } else {
            "completed"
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
