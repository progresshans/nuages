//! Custom presentations consume a scoped page. The application doesn't
//! need to name the editor's internal row type or reconstruct user grants.
use super::{Actor, AdminRegistration, EditorKey, Model, Resource, StaffRow};
use crate::{Context, Response, Result, data::Page as Rows};
use serde_json::Value;
use std::sync::Arc;

type Render = dyn Fn(&Context, Rows<Value>) -> Result<Response> + Send + Sync;

enum Screen {
    Template(&'static str),
    Handler(Arc<Render>),
}

pub(super) struct Page {
    slug: &'static str,
    label: &'static str,
    permit: fn(&Actor) -> bool,
    screen: Screen,
}

impl Page {
    pub(super) fn attach<M: Model>(self, resource: Resource<StaffRow<M>>) -> Resource<StaffRow<M>>
    where
        M::Id: EditorKey<M>,
    {
        let Self {
            slug,
            label,
            permit,
            screen,
        } = self;
        match screen {
            Screen::Template(template) => {
                resource.admin_list_page_for(slug, label, permit, template)
            }
            Screen::Handler(render) => resource.admin_page_for(slug, label, permit, move |view| {
                let render = Arc::clone(&render);
                async move {
                    // admin_page_for admits the staff member and checks permit
                    // before reaching this point. Reuse its columns and snapshot.
                    let rows = view.objects().page(view.page()?).await?;
                    render(&view, rows)
                }
            }),
        }
    }
}

impl<M> AdminRegistration<'_, M> {
    /// Add a GET-only rendering of one page of visible administrator columns.
    /// The supplied predicate further restricts both menu and direct access.
    /// The callback may render a template or return a download.
    pub fn page_for(
        self,
        slug: &'static str,
        label: &'static str,
        permit: fn(&Actor) -> bool,
        render: impl Fn(&Context, Rows<Value>) -> Result<Response> + Send + Sync + 'static,
    ) -> Self {
        self.options.pages.push(Page {
            slug,
            label,
            permit,
            screen: Screen::Handler(Arc::new(render)),
        });
        self
    }

    /// Render a staff page under the ordinary view permission.
    pub fn page(
        self,
        slug: &'static str,
        label: &'static str,
        render: impl Fn(&Context, Rows<Value>) -> Result<Response> + Send + Sync + 'static,
    ) -> Self {
        self.page_for(slug, label, |_| true, render)
    }

    /// Apply a custom template to the normal interactive list. Its search,
    /// sort, page boundaries and edit controls retain the editor's rules.
    pub fn list_page_for(
        self,
        slug: &'static str,
        label: &'static str,
        permit: fn(&Actor) -> bool,
        template: &'static str,
    ) -> Self {
        self.options.pages.push(Page {
            slug,
            label,
            permit,
            screen: Screen::Template(template),
        });
        self
    }
}
