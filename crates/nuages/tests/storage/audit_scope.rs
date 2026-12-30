//! Roll an existing application forward without guessing scope from its
//! current model rows or rewriting an existing event.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "scope.Organization", table = "audit_company")]
struct Organization {
    id: UuidKey<Self>,
    label: String,
}

#[derive(Model)]
#[model(name="scope.Invoice",table="audit_invoice",scope=company)]
struct Invoice {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    company: UuidRef<Organization>,
    paid: bool,
    version: Revision,
}

#[derive(Model)]
#[model(name="scope.Access",table="audit_access",scope=firm,unique(account,firm))]
struct Access {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    firm: UuidRef<Organization>,
    #[column(on_delete=Restrict)]
    account: Ref<User>,
    enabled: bool,
}

pub(super) fn register(app: App) -> App {
    app.model::<Organization>()
        .model::<Invoice>()
        .model::<Access>()
}

pub(super) struct Prior {
    user: Key<User>,
    company: UuidKey<Organization>,
    other: UuidKey<Organization>,
    invoice: UuidKey<Invoice>,
    request: String,
}

pub(super) async fn seed(app: &Application) -> Result<Prior> {
    let actor = app
        .auth()?
        .create_user("scope_operator", &UuidKey::<()>::new_v4()?.to_string())
        .await?;
    let user = actor.key_for::<User>().unwrap();
    let mut cmd = app.command(user).await?;
    let company = cmd
        .insert(vec![Organization::LABEL.set("A".into())])
        .await?
        .id;
    let other = cmd
        .insert(vec![Organization::LABEL.set("B".into())])
        .await?
        .id;
    cmd.scope(company)?;
    cmd.insert(vec![
        Access::ACCOUNT.set(Ref::new(user)),
        Access::ENABLED.set(true),
    ])
    .await?;
    let invoice = cmd.insert(vec![Invoice::PAID.set(false)]).await?.id;
    let request = cmd.request_id().to_owned();
    cmd.record(invoice, "imported", &["paid"], 1, false).await?;
    cmd.commit().await?;
    let old = app.audit_key(Invoice::NAME, invoice).await?;
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].scope, AuditScope::Legacy);
    Ok(Prior {
        user,
        company,
        other,
        invoice,
        request,
    })
}

pub(super) async fn exercise(app: &Application, prior: &Prior) -> Result<()> {
    let mut cmd = app.command(prior.user).await?;
    assert!(cmd.organization().is_none());
    cmd.record(prior.company, "registered", &["label"], 1, false)
        .await?;
    cmd.commit().await?;

    let mut denied = app.command(prior.user).await?;
    assert!(matches!(
        denied
            .membership(prior.other, Access::ACCOUNT, Access::ENABLED)
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        denied
            .membership(prior.company, Access::ACCOUNT, Access::ENABLED)
            .await,
        Err(Error::Storage)
    ));
    assert!(matches!(denied.commit().await, Err(Error::Storage)));

    let mut wrong = app.command(prior.user).await?;
    wrong.scope(prior.other)?;
    assert!(matches!(
        wrong
            .record(prior.invoice, "paid", &["paid"], 2, true)
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(wrong.commit().await, Err(Error::Storage)));
    let mut root = app.command(prior.user).await?;
    root.scope(prior.other)?;
    assert!(matches!(
        root.record(prior.company, "registered", &["label"], 1, true)
            .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(root.commit().await, Err(Error::Storage)));

    let mut cmd = app.command(prior.user).await?;
    let member = cmd
        .membership(prior.company, Access::ACCOUNT, Access::ENABLED)
        .await?;
    assert_eq!(member.account.id(), prior.user);
    assert_eq!(member.firm.id(), prior.company);
    assert_eq!(
        cmd.organization(),
        Some((Organization::TABLE, prior.company.into()))
    );
    let updated = cmd
        .update(
            &QuerySet::<Invoice>::new(Filter::all()),
            prior.invoice,
            Some(Revision::INITIAL),
            vec![Invoice::PAID.set(true)],
        )
        .await?;
    cmd.record(updated.id, "paid", &["paid"], updated.version.get(), true)
        .await?;
    cmd.commit().await?;
    let jobs = app.jobs().unwrap();
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    assert_eq!(
        notices
            .iter()
            .filter(|n| n.resource == Invoice::NAME && n.object_id == prior.invoice.to_string())
            .count(),
        1
    );
    Ok(())
}

pub(super) async fn verify(app: &Application, prior: &Prior) -> Result<()> {
    let root = app.audit_key(Organization::NAME, prior.company).await?;
    assert_eq!(root.len(), 1);
    assert_eq!(root[0].scope, AuditScope::Unscoped);
    let history = app.audit_key(Invoice::NAME, prior.invoice).await?;
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].request_id, prior.request);
    assert_eq!(history[0].scope, AuditScope::Legacy);
    assert_eq!(history[1].actor_id, prior.user.to_string());
    assert_eq!(history[1].action, "paid");
    assert_eq!(history[1].fields, ["paid"]);
    assert_eq!(history[1].version, Some(2));
    assert_eq!(
        history[1].scope,
        AuditScope::Organization {
            table: Organization::TABLE.into(),
            key: prior.company.into()
        }
    );
    Ok(())
}
