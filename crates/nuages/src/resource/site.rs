//! An opt-in, per-application directory. It lists only registered admin
//! surfaces and uses the same permission checks as the destination routes.
use std::{any::TypeId, collections::BTreeMap, pin::Pin, sync::Arc};

use axum::http::Method;
use serde_json::{Value, json};

use super::{Admin, Model, Permission, Policy, Resource};
use crate::{
    App, Context, Error, Response, Result,
    data::Kind,
    route::PathKind,
    web::{BodyKind, Endpoint, Format},
};

type Root = Option<&'static str>;
type Item<'a> = Pin<Box<dyn Future<Output = Result<Option<Section>>> + Send + 'a>>;

#[derive(serde::Serialize)]
struct Section {
    name: &'static str,
    label: &'static str,
    list: String,
    add: Option<String>,
    grants: Vec<&'static str>,
    pages: Vec<Value>,
    #[serde(skip)]
    history: bool,
}

trait Entry: Send + Sync {
    fn item<'a>(&'a self, ctx: &'a mut Context) -> Item<'a>;
}

impl<M: Policy<Site>, Site: 'static> Entry for Resource<M, Site> {
    fn item<'a>(&'a self, ctx: &'a mut Context) -> Item<'a> {
        Box::pin(async move {
            if self.organization.is_some() {
                // One denied membership must not invalidate an unrelated
                // section's transaction. Release each lease before the next.
                match self.member_snapshot(ctx, true).await {
                    Ok(Some(tx)) => tx.rollback().await?,
                    Ok(None) => return Err(Error::Internal),
                    Err(Error::NotFound | Error::Forbidden) => return Ok(None),
                    Err(error) => return Err(error),
                }
            } else if !self.admin_allows(ctx.actor()) {
                return Ok(None);
            }
            let admin = self.admin.as_ref().ok_or(Error::Internal)?;
            let manages = self.manages(ctx.actor());
            let add = (manages && self.can_create(ctx.actor()))
                .then(|| self.link(ctx, "admin", "add", None))
                .transpose()?;
            // Only summarize model grants on an already visible surface.
            // Record actions continue to require the row and write policies.
            let grants = if M::STAFF_PERMISSIONS {
                let actor = ctx.require_user()?;
                Permission::ALL
                    .into_iter()
                    .filter(|&grant| {
                        actor.can_model::<M>(grant)
                            && match grant {
                                Permission::View => true,
                                Permission::Add => add.is_some(),
                                Permission::Change | Permission::Delete => manages,
                            }
                    })
                    .map(Permission::name)
                    .collect()
            } else {
                Vec::new()
            };
            Ok(Some(Section {
                name: self.name,
                label: admin.label.unwrap_or(self.prefix()),
                list: self.link(ctx, "admin", "list", None)?,
                add,
                grants,
                pages: self.admin_links(ctx)?,
                history: admin.history && self.audited(),
            }))
        })
    }
}

#[derive(Default)]
pub(crate) struct Sites {
    homes: BTreeMap<Root, (String, Option<PathKind>)>,
    entries: BTreeMap<Root, Vec<(&'static str, Arc<dyn Entry>)>>,
    // Resolve after all modules have run so a parent may be registered first.
    staff_columns: BTreeMap<TypeId, Vec<&'static str>>,
    required_labels: Vec<(&'static str, TypeId, &'static str)>,
}

impl<M> Admin<M> {
    /// Group related sections together on the site's home page.
    pub fn group(mut self, title: &'static str) -> Self {
        self.group = Some(title);
        self
    }
}

impl App {
    /// Mount the unscoped staff directory. Registration order is immaterial.
    #[track_caller]
    pub fn admin_site(self, base: &str) -> Self {
        self.add_site(base, None, None)
    }

    /// A separate home for a scoped admin, e.g. "/offices/{org}/admin/".
    #[track_caller]
    pub fn admin_site_for<Root: Model>(self, base: &str) -> Self {
        let key = if Root::KEY_KIND == Kind::UuidKey {
            PathKind::Uuid
        } else {
            PathKind::Key
        };
        self.add_site(base, Some(Root::TABLE), Some(key))
    }

    #[track_caller]
    fn add_site(mut self, base: &str, root: Root, kind: Option<PathKind>) -> Self {
        if !Endpoint::valid_resource_base(base, kind)
            || self
                .registry
                .sites
                .homes
                .insert(root, (base.to_owned(), kind))
                .is_some()
        {
            self.reject(
                Error::Schema(format!("invalid or duplicate administration home {base}")),
                crate::Check::error(
                    "nuages.admin.home",
                    "Invalid or duplicate admin site.",
                    "Choose one valid admin path per scope.",
                ),
            );
        }
        self
    }
}

pub(crate) type HomeLinks = BTreeMap<Root, String>;

impl Sites {
    pub(super) fn register<M: Policy<Site>, Site: 'static>(
        &mut self,
        resource: &Arc<Resource<M, Site>>,
    ) -> Result<()> {
        let Some(admin) = &resource.admin else {
            return Ok(());
        };
        if let Some(owner) = &resource.standalone {
            self.staff_columns.insert(
                owner.model,
                M::FIELDS
                    .iter()
                    .filter(|f| {
                        resource.readable(f)
                            && (admin.columns.is_empty() || admin.columns.contains(f))
                    })
                    .map(|f| f.name)
                    .collect(),
            );
            for reference in &owner.references {
                self.required_labels.push((
                    resource.name,
                    reference.target,
                    reference.path.label.name,
                ));
            }
        }
        let root = M::SCOPE.map(M::field).transpose()?.and_then(|f| f.target);
        let group = admin.group.or_else(|| resource.namespace()).unwrap_or("");
        if admin.group.is_some() && group.trim().is_empty() {
            return Err(Error::Schema(format!(
                "{} needs a visible admin group",
                resource.name
            )));
        }
        self.entries
            .entry(root)
            .or_default()
            .push((group, resource.clone()));
        Ok(())
    }

    pub(crate) fn install(mut self, endpoints: &mut Vec<Endpoint>) -> Result<HomeLinks> {
        for (owner, target, label) in self.required_labels {
            if !self
                .staff_columns
                .get(&target)
                .is_some_and(|columns| columns.contains(&label))
            {
                return Err(Error::Schema(format!(
                    "{owner}: register the target staff editor with a visible {label} column"
                )));
            }
        }
        let mut links = HomeLinks::new();
        for (root, (base, kind)) in self.homes {
            let entries = self.entries.remove(&root).ok_or_else(|| {
                Error::Schema(format!("{base} has no admin sections in this scope"))
            })?;
            let name = root.map_or_else(
                || "admin_home".to_owned(),
                |table| format!("admin_home.{table}"),
            );
            let site = Arc::new(Directory { entries });
            endpoints.push(
                Endpoint::new(
                    name,
                    Method::GET,
                    base.clone(),
                    Format::Html,
                    BodyKind::Empty,
                    None,
                    move |ctx| site.clone().render(ctx),
                )
                .for_resource(PathKind::Key, kind),
            );
            links.insert(root, base);
        }
        Ok(links)
    }
}

struct Directory {
    entries: Vec<(&'static str, Arc<dyn Entry>)>,
}

impl Directory {
    async fn render(self: Arc<Self>, mut ctx: Context) -> Result<Response> {
        if !ctx.require_user()?.is_staff() {
            return Err(Error::Forbidden);
        }
        crate::input::only(&ctx.query, &[])?;
        let mut groups: BTreeMap<&str, Vec<Section>> = BTreeMap::new();
        let mut tracked = BTreeMap::new();
        for (label, entry) in &self.entries {
            if let Some(item) = entry.item(&mut ctx).await? {
                if item.history {
                    tracked.insert(item.name, item.label);
                }
                groups.entry(label).or_default().push(item);
            }
        }
        if groups.is_empty() && ctx.params.contains_key("org") {
            return Err(Error::NotFound);
        }
        let mut layout = ctx.base();
        if !ctx.params.contains_key("org")
            && !ctx.state.staff_models.is_empty()
            && ctx.actor().is_some_and(crate::auth::permission_manager)
        {
            layout["permissions_url"] = ctx.url_for("admin_permissions", &[])?.into();
        }
        layout["groups"] = json!(groups);
        if !tracked.is_empty() {
            let actor = ctx.require_user()?;
            let selected = actor.selected_organization();
            if selected.is_some() != ctx.params.contains_key("org") {
                return Err(Error::Forbidden);
            }
            let events = crate::effects::recent_actions(
                &ctx.state.pool,
                actor.id,
                ctx.state.audit_scope(selected),
                tracked.keys().copied(),
            )
            .await?;
            let mut recent = Vec::with_capacity(events.len());
            for (resource, action, seconds) in events {
                // Match the exact registered name even on a case-insensitive server.
                let label = tracked.get(resource.as_str()).ok_or(Error::Storage)?;
                let time = jiff::Timestamp::from_second(seconds).map_err(|_| Error::Storage)?;
                recent.push(
                    json!({"name":resource, "label":label,"action":action,"time":time.to_string()}),
                );
            }
            layout["recent"] = recent.into();
        }
        ctx.render("admin_home.html", layout, 200)
    }
}

impl Context {
    pub(crate) fn admin_home(&self) -> Option<String> {
        let actor = self.actor().filter(|actor| actor.is_staff())?;
        match actor.selected_organization() {
            Some((table, key)) => self
                .state
                .admin_homes
                .get(&Some(table))
                .map(|path| path.replace("{org}", &key.to_string())),
            None => self.state.admin_homes.get(&None).cloned(),
        }
    }
}
