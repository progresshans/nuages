//! A path selects a candidate organization. Only a fresh account and
//! membership on the transaction doing the work can authorize it.
use super::{Column, Context, Model, Policy, Registry, Resource};
use crate::{
    Error, Result,
    auth::Actor,
    data::{AccountRef, Entity, Relation, Store, Transaction},
    db::{Conn, TxMode},
    route::PathKind,
    web::Credential,
};
use std::{marker::PhantomData, pin::Pin};

type Admission<'a> = Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

pub(super) trait Organization: Send + Sync {
    fn kind(&self) -> PathKind;
    fn register(&self, registry: &mut Registry) -> Result<()>;
    fn admit<'a>(
        &'a self,
        tx: &'a mut Transaction,
        actor: &'a mut Actor,
        org: &'a str,
    ) -> Admission<'a>;
}

struct Check<Root, Member, Account, R> {
    root: PhantomData<fn() -> (Root, Account)>,
    valid: bool,
    user: Column<Member, R>,
    active: Column<Member, bool>,
    role: fn(&Member) -> Option<&str>,
}

impl<Root: Model, Member: Model, Account: Entity, R: AccountRef<Account>> Organization
    for Check<Root, Member, Account, R>
{
    fn kind(&self) -> PathKind {
        if Root::KEY_KIND == crate::data::Kind::UuidKey {
            PathKind::Uuid
        } else {
            PathKind::Key
        }
    }

    fn register(&self, registry: &mut Registry) -> Result<()> {
        if !self.valid {
            return Err(Error::Schema(
                "membership requires one matching organization scope column".into(),
            ));
        }
        Transaction::validate_membership::<Root, Member, Account>(self.user, self.active)
           .map_err(|_|Error::Schema(format!("{} requires a unique membership for each organization and account, and an active flag",Member::NAME)))?;
        registry.membership::<Root, Member, Account>()
    }

    fn admit<'a>(
        &'a self,
        tx: &'a mut Transaction,
        actor: &'a mut Actor,
        org: &'a str,
    ) -> Admission<'a> {
        Box::pin(async move {
            let key = org.parse::<Root::Id>().map_err(|_| Error::NotFound)?;
            let member = tx
                .membership::<Root, Member, Account, _>(actor, key, self.user, self.active)
                .await?;
            let role = (self.role)(&member)
                .filter(|s| !s.trim().is_empty())
                .ok_or(Error::NotFound)?;
            actor.select_organization::<Root>(key, role);
            Ok(())
        })
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Require a current active membership in the organization identified by
    /// the `{org}` segment of every generated base path. Return None to deny
    /// membership. Use `Actor::organization_role` in policy methods.
    pub fn membership<Root: Model, Member: Model, Account: Entity>(
        mut self,
        scope: Column<M, impl Relation<Root> + Store + 'static>,
        user: Column<Member, impl AccountRef<Account>>,
        active: Column<Member, bool>,
        role: fn(&Member) -> Option<&str>,
    ) -> Self {
        let valid = self.organization.is_none() && scope.scopes::<Root>();
        self.organization = Some(Box::new(Check::<Root, Member, Account, _> {
            root: PhantomData,
            valid,
            user,
            active,
            role,
        }));
        self
    }

    pub(crate) fn organization_kind(&self) -> Option<PathKind> {
        self.organization.as_ref().map(|org| org.kind())
    }

    // A nested resource inherits authority, never another selector. A public
    // child may be shared. A scoped child must use the same root table.
    pub(super) fn register_organization(
        &self,
        registry: &mut Registry,
        embedded: bool,
        parent: Option<&'static str>,
    ) -> Result<Option<&'static str>> {
        let invalid = || {
            Error::Schema(format!(
                "{} requires exactly one matching organization membership",
                self.name
            ))
        };
        let Some(name) = M::SCOPE else {
            return if self.organization.is_some() {
                Err(invalid())
            } else {
                Ok(parent)
            };
        };
        let field = M::field(name)?;
        let root = field.target.ok_or_else(invalid)?;
        let options = self.rules.options(field);
        if !self.read_only && (options.writable(field, true) || options.writable(field, false)) {
            return Err(Error::Schema(format!(
                "{}.{} must not accept an organization from input",
                self.name, name
            )));
        }
        if embedded {
            if parent != Some(root) || self.organization.is_some() {
                return Err(invalid());
            }
        } else {
            self.organization
                .as_ref()
                .ok_or_else(invalid)?
                .register(registry)?;
            if self.audited() || self.writes_from_actions() {
                registry.require_audit_scopes();
            }
        }
        Ok(Some(root))
    }

    /// Every write, including an individual bulk action or an attachment
    /// change, uses a new lock even if the same request already did a read.
    pub(super) async fn authorize_write(
        &self,
        ctx: &Context,
        tx: &mut Transaction,
    ) -> Result<Actor> {
        let mut actor = ctx
            .auth()?
            .actor_on(tx.connection_mut(), ctx.session()?)
            .await?;
        if let Some(org) = &self.organization {
            org.admit(tx, &mut actor, ctx.param("org")?).await?;
        }
        Ok(actor)
    }

    pub(super) async fn member_snapshot(
        &self,
        ctx: &mut Context,
        admin: bool,
    ) -> Result<Option<Transaction>> {
        if !admin && self.organization.is_none() {
            return Ok(None);
        }
        self.actor_snapshot(ctx, admin).await.map(Some)
    }

    pub(super) async fn actor_snapshot(
        &self,
        ctx: &mut Context,
        admin: bool,
    ) -> Result<Transaction> {
        ctx.require_user()?;
        let mut tx = ctx.state.transaction_for(TxMode::Snapshot, None).await?;
        let mut actor = ctx
            .auth()?
            .reader_on(tx.connection_mut(), ctx.session()?)
            .await?;
        if let Some(organization) = &self.organization {
            organization
                .admit(&mut tx, &mut actor, ctx.param("org")?)
                .await?;
        }
        if admin && !self.admin_allows(Some(&actor)) {
            return Err(Error::Forbidden);
        }
        let Some(Credential::Session(session)) = &mut ctx.credential else {
            return Err(Error::LoginRequired);
        };
        session.set_request_actor(actor)?;
        Ok(tx)
    }
}

/// Simple reads keep their normal pooled connection. Scoped reads use
/// exactly the snapshot that established the permissions for this request.
pub(super) enum Read {
    Pool(Conn),
    Snapshot(Box<Transaction>),
}
impl Read {
    pub(super) async fn open(ctx: &Context, member: Option<Transaction>) -> Result<Self> {
        Ok(match member {
            Some(tx) => Self::Snapshot(Box::new(tx)),
            None => Self::Pool(ctx.state.pool.acquire().await?),
        })
    }
    pub(super) fn connection(&mut self) -> &mut Conn {
        match self {
            Self::Pool(db) => db,
            Self::Snapshot(tx) => tx.connection_mut(),
        }
    }
}
