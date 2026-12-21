//! Extra screens inherit an installed admin's base path and policy. They
//! never accept a public route, a client-supplied projection or a write verb.
use std::{collections::BTreeSet, sync::Arc};

use serde_json::{Value, json};

use super::{ListView, Policy, Resource};
use crate::{
    Context, Error, Response, Result, Route, app::Registry, route::PathKind, web::Handler,
};

pub(super) struct Page<M, Site> {
    slug: &'static str,
    label: &'static str,
    handler: Handler<ListView<M, Site>>,
}

impl<M, Site> Page<M, Site> {
    fn name(&self, prefix: &str) -> String {
        format!("admin_{prefix}_page_{}", self.slug)
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Add a staff-only GET page under the admin's `pages/{slug}/` path.
    /// The handler sees the current membership and the selected admin columns
    /// through the same read snapshot. Only the usual page and language query
    /// parameters are accepted. API-only applications omit these pages.
    pub fn admin_page<F, Fut>(mut self, slug: &'static str, label: &'static str, handler: F) -> Self
    where
        F: Fn(ListView<M, Site>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        self.admin_pages.push(Page {
            slug,
            label,
            handler: Arc::new(move |view| Box::pin(handler(view))),
        });
        self
    }

    pub(super) fn validate_admin_pages(&self) -> Result<()> {
        if self.admin.is_none() && !self.admin_pages.is_empty() {
            return Err(Error::Schema(format!(
                "{}: admin pages require an admin path",
                self.name
            )));
        }
        let mut seen = BTreeSet::new();
        for page in &self.admin_pages {
            if page.slug.is_empty()
                || !page
                    .slug
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                || !seen.insert(page.slug)
                || page.label.trim().is_empty()
                || page.label.chars().any(char::is_control)
            {
                return Err(Error::Schema(format!(
                    "{}: expected a unique admin page slug and a nonempty label",
                    self.name
                )));
            }
        }
        Ok(())
    }

    pub(super) fn register_admin_pages(self: &Arc<Self>, registry: &mut Registry) -> Result<()> {
        let Some(admin) = &self.admin else {
            return Ok(());
        };
        for page in &self.admin_pages {
            let path = format!("{}pages/{}/", admin.base, page.slug);
            let handler = page.handler.clone();
            let mut route = Route::list_page(
                &page.name(self.prefix()),
                &path,
                move |mut view: ListView<M, Site>| {
                    let handler = handler.clone();
                    async move {
                        // Even a handler returning a constant must pass admission.
                        view.authorize(true).await?;
                        handler(view).await
                    }
                },
            );
            if self.organization_kind() == Some(PathKind::Uuid) {
                route = route.uuid("org");
            }
            let resource = self.clone();
            route.bind(registry, move |ctx| ListView::new(ctx, resource.clone()))?;
        }
        Ok(())
    }

    pub(super) fn admin_links(&self, ctx: &Context) -> Result<Vec<Value>> {
        self.admin_pages
            .iter()
            .map(|page| {
                let url = self.resource_url(ctx, &page.name(self.prefix()), &[])?;
                Ok(json!({"url":url,"label":page.label}))
            })
            .collect()
    }
}
