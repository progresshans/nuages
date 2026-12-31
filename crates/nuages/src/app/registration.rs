//! Preserve the caller of each declaration, even if a model is first
//! discovered through a relationship or has several mounted resources.
use super::{
    App, Check, Error, MembershipPlan, Migrations, Model, ModelPlan, Registration, Registry,
    Result, TypeId,
};
use crate::resource::{Policy, Resource};

impl Registry {
    pub(crate) fn membership<Root: Model, Member: Model, Account: crate::data::Entity>(
        &mut self,
    ) -> Result<()> {
        self.requires_accounts = true;
        self.model::<Root>()?;
        self.model::<Member>()?;
        self.memberships.push(MembershipPlan {
            root: TypeId::of::<Root>(),
            member: TypeId::of::<Member>(),
            account: TypeId::of::<Account>(),
            name: Member::NAME,
        });
        Ok(())
    }
    pub(crate) fn require_audit_scopes(&mut self) {
        self.audit_scopes = true;
    }

    pub(crate) fn mount<M: Policy<Site>, Site: 'static>(&mut self) -> Result<()> {
        self.model::<M>()?;
        let model = self.models.get_mut(M::NAME).ok_or(Error::Internal)?;
        if !self.independent && model.standalone_admin.is_some() {
            return Err(Self::conflicting_admin(M::NAME));
        }
        let site = TypeId::of::<Site>();
        if model.policy_site.is_some_and(|(active, _)| active != site) {
            return Err(Error::Schema(format!(
                "{} cannot use different policy sites within one application",
                M::NAME
            )));
        }
        if !self.independent && !model.protected {
            // Retain the declaration responsible for closing direct access.
            model.policy_site = Some((site, self.origin));
        }
        model.policy_site.get_or_insert((site, self.origin));
        model.protected |= !self.independent;
        model.staff_permissions |= M::STAFF_PERMISSIONS;
        model.audit |= !self.independent && M::STAFF_PERMISSIONS;
        Ok(())
    }
    fn conflicting_admin(name: &str) -> Error {
        Error::Schema(format!(
            "{name} is protected by App::mount. Configure Admin on that resource to retain its policy"
        ))
    }

    pub(crate) fn standalone_admin<M: Model>(&mut self) -> Result<()> {
        self.model::<M>()?;
        let model = self.models.get_mut(M::NAME).ok_or(Error::Internal)?;
        if model.protected {
            return Err(Self::conflicting_admin(M::NAME));
        }
        if let Some(origin) = model.standalone_admin {
            return Err(Error::Schema(format!(
                "duplicate admin for {} first registered at {origin}",
                M::NAME
            )));
        }
        model.standalone_admin = Some(self.origin);
        model.staff_permissions = true;
        self.access
            .staff_grants
            .insert((TypeId::of::<M>(), TypeId::of::<()>()));
        Ok(())
    }

    pub(crate) fn model<M: Model>(&mut self) -> Result<()> {
        if let Some(old) = self.models.get(M::NAME) {
            if old.rust_type != TypeId::of::<M>() {
                return Err(Error::Schema(format!(
                    "duplicate model {} first registered at {}",
                    M::NAME,
                    old.origin
                )));
            }
            return Ok(());
        }
        self.models.insert(
            M::NAME,
            ModelPlan {
                origin: self.origin,
                rust_type: TypeId::of::<M>(),
                rust_name: M::RUST_NAME,
                projectable: M::COLUMNS,
                policy_site: None,
                standalone_admin: None,
                protected: false,
                staff_permissions: false,
                explicit_model: None,
                reports: Default::default(),
                fields: M::FIELDS,
                account_reference: M::account_reference,
                register: Migrations::model_only::<M>,
                link_endpoints: None,
                audit: M::AUDIT_REQUIRED,
            },
        );
        for link in M::LINKS {
            (link.register)(self)?;
        }
        Ok(())
    }

    pub(crate) fn auto_link<P: Model, L: Model, T: Model>(&mut self) -> Result<()> {
        self.model::<L>()?;
        self.models
            .get_mut(L::NAME)
            .ok_or(Error::Internal)?
            .link_endpoints = Some([(P::NAME, TypeId::of::<P>()), (T::NAME, TypeId::of::<T>())]);
        Ok(())
    }
}

// Keep resources typed until all modules have declared the staff directory
// and its handle bindings. They are installed once, in declaration order,
// before any diagnostics, schema inspection, or route indexing.
pub(super) struct Mount {
    origin: Registration,
    kind: &'static str,
    name: &'static str,
    bind: Box<dyn FnOnce(&mut Registry) -> Result<()> + Send + Sync>,
}

impl App {
    /// Install a bare composite-key model without creating an object-ID
    /// route, audit entry point or implicit administrative surface.
    #[track_caller]
    pub fn composite<M: crate::data::CompositeModel>(self) -> Self {
        self.register("composite", M::NAME, |registry| {
            if let Some(old) = registry.models.get(M::NAME) {
                if old.rust_type == TypeId::of::<M>() {
                    return Ok(());
                }
                return Err(Error::Schema(format!(
                    "duplicate model {} first registered at {}",
                    M::NAME,
                    old.origin
                )));
            }
            registry.models.insert(
                M::NAME,
                ModelPlan {
                    origin: registry.origin,
                    rust_type: TypeId::of::<M>(),
                    rust_name: std::any::type_name::<M>(),
                    projectable: &[],
                    policy_site: None,
                    standalone_admin: None,
                    protected: false,
                    staff_permissions: false,
                    explicit_model: Some(registry.origin),
                    reports: Default::default(),
                    fields: M::FIELDS,
                    account_reference: |_| None,
                    register: Migrations::composite::<M>,
                    link_endpoints: None,
                    audit: false,
                },
            );
            Ok(())
        })
    }

    pub(crate) fn defer_mount(
        mut self,
        origin: Registration,
        kind: &'static str,
        name: &'static str,
        bind: impl FnOnce(&mut Registry) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.resources.push(Mount {
            origin,
            kind,
            name,
            bind: Box::new(bind),
        });
        self
    }

    pub(super) fn bind_resources(mut self) -> Self {
        for mount in std::mem::take(&mut self.resources) {
            self = self.register_at(mount.origin, mount.kind, mount.name, mount.bind);
        }
        self
    }

    #[track_caller]
    pub(super) fn register(
        self,
        kind: &str,
        name: &str,
        bind: impl FnOnce(&mut Registry) -> Result<()>,
    ) -> Self {
        self.register_at(Registration::caller(), kind, name, bind)
    }

    pub(crate) fn register_at(
        mut self,
        origin: Registration,
        kind: &str,
        name: &str,
        bind: impl FnOnce(&mut Registry) -> Result<()>,
    ) -> Self {
        let start = self.registry.endpoints.len();
        self.registry.origin = origin;
        let result = bind(&mut self.registry);
        self.registry.origin = Registration::default();
        match result {
            Ok(()) => {
                // An app mount may create multiple routes, including inline
                // children. Keep the site with the endpoint through api_only.
                for endpoint in &mut self.registry.endpoints[start..] {
                    endpoint.origin = origin;
                }
            }
            Err(err) => {
                self.registry.endpoints.truncate(start);
                self.reject(
                    origin.explain(err, kind, name),
                    Check::declaration(kind, name),
                );
            }
        }
        self
    }

    #[track_caller]
    pub fn model<M: Model>(self) -> Self {
        self.register("model", M::NAME, |registry| {
            registry.model::<M>()?;
            if let Some(model) = registry.models.get_mut(M::NAME) {
                model.explicit_model.get_or_insert(registry.origin);
            }
            Ok(())
        })
    }
    /// Protect this model and its nested resources against direct ORM access.
    /// All reads and changes must continue through the registered policies.
    #[track_caller]
    pub fn mount<M: Policy<Site>, Site: 'static>(self, resource: Resource<M, Site>) -> Self {
        self.install_resource(resource, false)
    }

    /// Install an HTTP surface without changing the model's storage contract.
    ///
    /// The resource's policy, schema, field masks and membership checks still
    /// apply to its routes and named reports. Direct ORM access is for trusted
    /// application code and does not apply the HTTP policy. A required audit
    /// or any [App::mount] on this model continues to disallow direct access.
    #[track_caller]
    pub fn resource<M: Policy<Site>, Site: 'static>(self, resource: Resource<M, Site>) -> Self {
        self.install_resource(resource, true)
    }

    #[track_caller]
    fn install_resource<M: Policy<Site>, Site: 'static>(
        self,
        resource: Resource<M, Site>,
        independent: bool,
    ) -> Self {
        self.defer_mount(Registration::caller(), "model", M::NAME, move |registry| {
            let resource = resource.bind_admin(&mut registry.sites)?;
            let previous = registry.requires_accounts;
            registry.independent = independent;
            let result = resource.install(registry);
            registry.independent = false;
            result?;
            if !previous && registry.requires_accounts {
                registry.account_model = Some((M::NAME, registry.origin));
            }
            Ok(())
        })
    }
}
