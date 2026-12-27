//! Extra screens inherit an installed admin's base path and policy. They
//! never accept a public route, a client-supplied projection or a write verb.
use std::{collections::BTreeSet, sync::Arc};

use serde_json::{Value, json};

use super::{FieldAccess, ListView, Policy, Resource};
use crate::{
    Context, Error, Response, Result, Route, app::Registry, auth::Actor, route::PathKind,
    web::Handler,
};

enum Screen<M, Site> {
    Custom(Handler<ListView<M, Site>>),
    Listing(&'static str),
}

pub(super) struct Page<M, Site> {
    slug: &'static str,
    label: &'static str,
    permit: fn(&Actor) -> bool,
    screen: Screen<M, Site>,
}

/// Only the presentation and the additional access check vary between list
/// pages. The registered resource still owns the query and every row action.
#[derive(Clone, Copy)]
pub(super) struct ListPage {
    pub(super) label: &'static str,
    pub(super) template: &'static str,
    pub(super) permit: fn(&Actor) -> bool,
}

impl<M, Site> Page<M, Site> {
    fn name(&self, prefix: &str) -> String {
        format!("admin_{prefix}_page_{}", self.slug)
    }

    pub(super) fn listing(&self) -> Option<(&'static str, ListPage)> {
        let Screen::Listing(template) = &self.screen else {
            return None;
        };
        Some((
            self.slug,
            ListPage {
                label: self.label,
                template,
                permit: self.permit,
            },
        ))
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Add a staff-only GET page under the admin's `pages/{slug}/` path.
    /// The handler sees the current membership and the selected admin columns
    /// through the same read snapshot. Only the usual page and language query
    /// parameters are accepted. API-only applications omit these pages.
    pub fn admin_page<F, Fut>(self, slug: &'static str, label: &'static str, handler: F) -> Self
    where
        F: Fn(ListView<M, Site>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        self.admin_page_for(slug, label, |_| true, handler)
    }

    /// Restrict a custom page (including a download) on the directory,
    /// the resource menu and direct visits. The predicate can only narrow
    /// access after the normal staff, organization and model checks.
    pub fn admin_page_for<F, Fut>(
        mut self,
        slug: &'static str,
        label: &'static str,
        permit: fn(&Actor) -> bool,
        handler: F,
    ) -> Self
    where
        F: Fn(ListView<M, Site>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        self.admin_pages.push(Page {
            slug,
            label,
            permit,
            screen: Screen::Custom(Arc::new(move |view| Box::pin(handler(view)))),
        });
        self
    }

    /// Add a named GET screen using the normal admin list's columns,
    /// controls, search, filters, ordering, pagination and row permissions.
    /// Its template receives the same context as `Admin::list_template`.
    pub fn admin_list_page(
        self,
        slug: &'static str,
        label: &'static str,
        template: &'static str,
    ) -> Self {
        self.admin_list_page_for(slug, label, |_| true, template)
    }

    /// Like [Self::admin_list_page], with an additional page permission.
    /// This does not grant or revoke access to the underlying model routes.
    pub fn admin_list_page_for(
        mut self,
        slug: &'static str,
        label: &'static str,
        permit: fn(&Actor) -> bool,
        template: &'static str,
    ) -> Self {
        self.admin_pages.push(Page {
            slug,
            label,
            permit,
            screen: Screen::Listing(template),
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
            let handler = match &page.screen {
                Screen::Listing(template) => {
                    // Registered with the built-in list's query validation.
                    registry.detail_templates.insert(*template);
                    continue;
                }
                Screen::Custom(handler) => handler.clone(),
            };
            let path = format!("{}pages/{}/", admin.base, page.slug);
            let permit = page.permit;
            let mut route = Route::list_page(
                &page.name(self.prefix()),
                &path,
                move |mut view: ListView<M, Site>| {
                    let handler = handler.clone();
                    async move {
                        // Even a handler returning a constant must pass admission.
                        view.authorize(true).await?;
                        if !permit(view.require_user()?) {
                            return Err(Error::Forbidden);
                        }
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
            .filter(|page| ctx.actor().is_some_and(page.permit))
            .map(|page| {
                let url = self.resource_url(ctx, &page.name(self.prefix()), &[])?;
                Ok(json!({"url":url,"label":page.label}))
            })
            .collect()
    }

    /// Reuse the existing form and its selector query. Never fetch choices
    /// while building a list, or infer permission from readable columns.
    pub(super) fn picker_links(
        &self,
        target: Option<&str>,
        access: &FieldAccess<M>,
        create: bool,
    ) -> Value {
        let mut links = json!({});
        if let Some(path) = target {
            for field in M::FIELDS {
                if self.has_picker(field)
                    && access.permits_input(field, create)
                    && self.rules.options(field).writable(field, create)
                {
                    let name = self.input_name(field);
                    let query = crate::web::encode([("pick", name)]);
                    links[name] = format!("{path}?{query}").into();
                }
            }
        }
        links
    }
}
