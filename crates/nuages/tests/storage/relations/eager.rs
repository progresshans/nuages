//! An employee can refer to two other employees, and owns at most one
//! published or draft profile per organization.
use super::*;

#[derive(Model)]
#[model(name = "lineup.Employee", table = "rel_employee", scope = team)]
struct Employee {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    team: UuidRef<Team>,
    name: String,
    #[column(on_delete = Restrict)]
    supervisor: Option<Ref<Self>>,
    #[column(on_delete = Restrict)]
    backup: Option<Ref<Self>>,
    active: bool,
}

#[derive(Model)]
#[model(name = "lineup.Profile", table = "rel_profile", scope = team, unique(team, employee))]
struct Profile {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    team: UuidRef<Team>,
    #[column(on_delete = Restrict)]
    employee: Ref<Employee>,
    bio: Option<String>,
    published: bool,
}

pub(super) fn register(app: App) -> App {
    app.model::<Employee>().model::<Profile>()
}

fn employee(
    name: &str,
    active: bool,
    supervisor: Option<Key<Employee>>,
    backup: Option<Key<Employee>>,
) -> Vec<Assignment<Employee>> {
    vec![
        Employee::NAME.set(name.into()),
        Employee::ACTIVE.set(active),
        Employee::SUPERVISOR.set(supervisor.map(Ref::new)),
        Employee::BACKUP.set(backup.map(Ref::new)),
    ]
}

pub(super) async fn staff(tx: &mut Transaction) -> Result<()> {
    let alice = tx.insert(employee("Alice", true, None, None)).await?.id;
    let bob = tx.insert(employee("Bob", false, None, None)).await?.id;
    let c = tx
        .insert(employee("C", true, Some(bob), Some(alice)))
        .await?
        .id;
    let d = tx
        .insert(employee("D", true, Some(alice), Some(bob)))
        .await?
        .id;
    let e = tx.insert(employee("E", true, Some(alice), None)).await?.id;
    for (id, published, bio) in [(d, true, None), (e, false, Some("draft".to_string()))] {
        tx.insert(vec![
            Profile::EMPLOYEE.set(Ref::new(id)),
            Profile::BIO.set(bio),
            Profile::PUBLISHED.set(published),
        ])
        .await?;
    }

    let pair = Employee::filter(|e| e.supervisor.name.eq("Alice") & e.backup.name.eq("Bob"));
    assert_eq!(tx.keys(&pair).await?, [d]);
    let roles = Employee::order_by(|e| (e.supervisor.name.asc(), e.backup.name.asc(), e.id.asc()));
    assert_eq!(tx.keys(&roles).await?, [d, e, c, alice, bob]);
    // A supervisor key can be shared. A later term still breaks ties.
    let reports = Employee::order_by(|e| (e.supervisor.id.asc(), e.id));
    assert_eq!(tx.keys(&reports).await?, [e, d, c, bob, alice]);
    let staff = Employee::query();
    let team = staff
        .refine(Employee::SUPERVISOR.is_not_null())
        .order_by_expr(Employee::NAME.desc());
    let active = staff
        .refine(Employee::ACTIVE.eq(true))
        .order_by_expr(Employee::NAME.asc());
    let public = Profile::query().filter_expr(Profile::PUBLISHED.eq(true));
    // Ordering by the optional supervisor's name puts the missing match last.
    // Ties use the original parent order. A missing profile differs from an
    // admitted one whose nullable biography was left blank.
    let roster = team
        .project(Employee::ID)
        .select_related(Employee::SUPERVISOR, active.project(Employee::NAME))?
        .select_related(Employee::BACKUP, staff.project(Employee::NAME))?
        .select_reverse(Profile::EMPLOYEE, public.project(Profile::BIO))?;
    let page = roster.page(tx, 1, 2).await?;
    assert!(page.has_next);
    assert_eq!(
        page.items,
        [
            (((e, Some("Alice".into())), None), None),
            (((d, Some("Alice".into())), Some("Bob".into())), Some(None)),
        ]
    );
    let end = roster.page(tx, 2, 2).await?;
    assert_eq!(end.items, [(((c, None), Some("Alice".into())), None)]);
    assert!(!end.has_next);
    // A non-null name still has a missing value on a LEFT JOIN.
    let missing_first = active
        .clone()
        .order_by_expr(Employee::NAME.asc().nulls_first());
    let page = team
        .project(Employee::ID)
        .select_related(Employee::SUPERVISOR, missing_first.project(Employee::NAME))?
        .page(tx, 1, 2)
        .await?;
    assert_eq!(page.items, [(c, None), (e, Some("Alice".into()))]);
    assert!(matches!(
        staff
            .project(Employee::ID)
            .select_reverse(Employee::SUPERVISOR, staff.project(Employee::ID)),
        Err(Error::Invalid(_))
    ));

    let supervised = active.referenced_by(Employee::SUPERVISOR)?;
    assert_eq!(tx.keys(&team.refine(supervised.clone())).await?, [e, d]);
    assert_eq!(
        tx.keys(&staff.refine(!supervised.clone())).await?,
        [alice, bob, c]
    );
    // There are two reports for Alice. Neither DISTINCT nor application
    // deduplication is needed when we count the matching supervisors.
    let supervisors = staff.refine(team.related(Employee::SUPERVISOR)?);
    assert_eq!(tx.count(&supervisors).await?, 2);
    let profiles = public.project(Profile::ID);
    let children = supervisors
        .project(Employee::ID)
        .select_reverse(Profile::EMPLOYEE, profiles)?
        .load_page(tx, 1, 2)
        .await?
        .prefetch(Employee::SUPERVISOR, team.project(Employee::ID))
        .await?
        .into_page();
    assert_eq!(
        children.items,
        [((alice, None), vec![e, d]), ((bob, None), vec![c])]
    );
    // Alice has no supervisor and matches first. Mutating her before
    // evaluating D and E must not make them lose an active supervisor.
    let missing = staff
        .refine(!supervised)
        .filter_expr(Employee::ACTIVE.eq(true));
    assert_eq!(
        tx.update_where(&missing, vec![Employee::ACTIVE.set(false)])
            .await?,
        2
    );
    assert_eq!(tx.keys(&active).await?, [d, e]);
    Ok(())
}

pub(super) async fn program(
    tx: &mut Transaction,
    shows: &QuerySet<Show>,
    speakers: &QuerySet<Speaker>,
    lineup: &QuerySet<Appearance>,
    tickets: &QuerySet<Ticket>,
    ids: [Key<Show>; 4],
) -> Result<()> {
    let [first, second, third, last] = ids;
    let participating = lineup.refine(speakers.referenced_by(Appearance::SPEAKER)?);
    let scheduled = shows.refine(participating.related(Appearance::SHOW)?);
    assert_eq!(tx.keys(&scheduled).await?, [first, last]);
    // Two independent collections cannot multiply one another.
    let stats = tx
        .annotate_page(
            shows.project(Show::ID),
            (
                tickets.related_count(Ticket::SHOW)?,
                participating.related_count(Appearance::SHOW)?,
            ),
            1,
            4,
        )
        .await?;
    assert_eq!(
        stats.items,
        [
            (first, (2, 2)),
            (second, (1, 0)),
            (third, (0, 0)),
            (last, (1, 1))
        ]
    );
    let names = speakers.project(Speaker::NAME);
    let page = shows
        .project(Show::ID)
        .load_page(tx, 1, 3)
        .await?
        .prefetch(Ticket::SHOW, tickets.project(Ticket::SEAT))
        .await?
        .prefetch_through(lineup, Appearance::SHOW, Appearance::SPEAKER, names)
        .await?
        .into_page();
    assert!(page.has_next);
    assert_eq!(
        page.items,
        [
            ((first, vec![3, 1]), vec![Some("Kim".to_owned()), None]),
            ((second, vec![4]), vec![]),
            ((third, vec![]), vec![]),
        ]
    );
    let empty = shows
        .project(Show::NAME)
        .load_page(tx, 3, 3)
        .await?
        .prefetch(Ticket::SHOW, tickets.project(Ticket::SEAT))
        .await?
        .into_page();
    assert!(empty.items.is_empty() && !empty.has_next && empty.page == 3);
    let protected = Review::query();
    assert!(matches!(
        shows
            .project(Show::NAME)
            .load_page(tx, 3, 3)
            .await?
            .prefetch_through(
                lineup,
                Appearance::SHOW,
                Appearance::SPEAKER,
                speakers
                    .refine(protected.related(Review::SPEAKER)?)
                    .project(Speaker::NAME)
            )
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        shows
            .project(Show::NAME)
            .select_related(Show::LEAD, speakers.project(Speaker::NOTES)),
        Err(Error::Forbidden)
    ));
    Ok(())
}
