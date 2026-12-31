use nuages::prelude::*;

#[derive(Model)]
#[model(name = "studio.Project", table = "studio_project")]
struct Project {
    id: UuidKey<Self>,
    name: String,
    version: Revision,
}

#[derive(Model)]
#[model(name = "studio.Part", table = "studio_part")]
struct Part {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    project: UuidRef<Project>,
    #[column(on_delete=Restrict)]
    copy: Option<UuidRef<Project>>,
    label: String,
    version: Revision,
}

#[derive(Model)]
#[model(name = "studio.Link", table = "studio_link")]
struct Link {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    source: UuidRef<Project>,
    #[column(on_delete=Restrict)]
    target: UuidRef<Project>,
    version: Revision,
}

#[test]
fn inline_registration_needs_a_unique_link_and_an_independent_child() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = || App::new("Studio").accounts(Accounts::username());
    for declaration in [
        site().admin(|admin| {
            admin.register::<Project>().inline::<Link>();
        }),
        site().admin(|admin| {
            admin.register::<Project>().inline::<Part>();
            admin.register::<Part>();
        }),
        site().admin(|admin| {
            admin.register::<Project>().inline_named(
                "parts",
                Part::COPY,
                ChildWrites::new().create(),
            );
        }),
        site().admin(|admin| {
            admin.register::<Project>().read_only().inline::<Part>();
        }),
    ] {
        assert!(matches!(
            declaration.project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn a_named_inline_cannot_override_its_parent_and_needs_child_permissions() -> Result<()> {
    use Permission::*;
    let app = App::new("Studio")
        .accounts(Accounts::username())
        .admin(|admin| {
            admin.register::<Project>().inline_named(
                "parts",
                Part::PROJECT,
                ChildWrites::new().create().update().delete(),
            );
        })
        .test()
        .await?;
    let user = app
        .test_staff::<Project>("editor", &[View, Add, Change])
        .await?;
    let mut staff = user.login().await?;
    let add = "/admin/studio/project/add/";
    let data = &[("name", "P"), ("inline.parts.0.label", "A")];
    staff.post_form(add, data).await?.expect_status(403);
    assert_eq!(app.scope(Project::count()).await?, 0);
    app.auth()?
        .set_model_permissions::<Part>(user.id(), &[View, Add, Change])
        .await?;
    let mut staff = user.login().await?;
    staff
        .post_form(
            add,
            &[
                ("name", "P"),
                ("inline.parts.0.label", "A"),
                ("inline.parts.0.project", "other"),
            ],
        )
        .await?
        .expect_status(403);
    assert_eq!(app.scope(Project::count()).await?, 0);
    staff.post_form(add, data).await?.expect_status(303);
    let p = app.scope(Project::one()).await?;
    let part = app.scope(Part::one()).await?;
    assert_eq!(part.project.id(), p.id());
    assert_eq!(part.label, "A");
    let edit = format!("/admin/studio/project/{}/change/", p.id());
    let remove = &[
        ("version", "1"),
        ("name", "New"),
        ("inline.parts.0.id", "1"),
        ("inline.parts.0.version", "1"),
        ("inline.parts.0.delete", "on"),
    ];
    staff.post_form(&edit, remove).await?.expect_status(403);
    assert_eq!(app.scope(Project::one()).await?.name, "P");
    assert_eq!(app.scope(Part::count()).await?, 1);
    app.auth()?
        .set_model_permissions::<Part>(user.id(), &[View, Change, Delete])
        .await?;
    let mut staff = user.login().await?;
    staff.post_form(&edit, remove).await?.expect_status(303);
    assert_eq!(app.scope(Project::one()).await?.name, "New");
    assert_eq!(app.scope(Part::count()).await?, 0);
    app.close().await
}

#[tokio::test]
async fn inline_only_paging_rechecks_the_parent_and_edits_the_second_page() -> Result<()> {
    use Permission::*;
    let app = App::new("Studio")
        .accounts(Accounts::username())
        .admin(|admin| {
            admin.register::<Project>().inline::<Part>();
        })
        .test()
        .await?;
    let user = app
        .test_staff::<Project>("studio_editor", &[View, Change])
        .await?;
    app.auth()?
        .set_model_permissions::<Part>(user.id(), &[View, Change])
        .await?;
    let parent = app
        .scope(Project::create([Project::NAME.set("Catalog".into())]))
        .await?;
    let other = app
        .scope(Project::create([Project::NAME.set("Separate".into())]))
        .await?;
    for index in 1..=22 {
        let id = if index == 22 { other.id() } else { parent.id() };
        app.scope(Part::create([
            Part::PROJECT.set(UuidRef::new(id)),
            Part::LABEL.set(format!("Item-{index:02}")),
        ]))
        .await?;
    }
    let edit = format!("/admin/studio/project/{}/change/", parent.id());
    let page = format!("{edit}?inline=studio_part&page=2");
    let mut staff = user.login().await?;
    let first = staff.get(&edit).await?.expect_status(200);
    let html = first.text()?.replace("&amp;", "&");
    assert!(html.contains("inline=studio_part&page=2"));
    assert!(html.contains("Item-21") && !html.contains("Item-01") && !html.contains("Item-22"));
    let second = staff.get(&page).await?.expect_status(200);
    let html = second.text()?.replace("&amp;", "&");
    assert!(html.contains("inline=studio_part&page=1"));
    assert!(html.contains("Item-01") && !html.contains("Item-22"));
    let update = &[
        ("name", "Catalog"),
        ("version", "1"),
        ("inline.studio_part.0.id", "1"),
        ("inline.studio_part.0.version", "1"),
        ("inline.studio_part.0.label", "Revised"),
    ];
    staff.post_form(&edit, update).await?.expect_status(303);
    assert_eq!(app.scope(Part::get(Key::new(1)?)).await?.label, "Revised");
    staff
        .get(&format!("{edit}?inline=other&page=1"))
        .await?
        .expect_status(400);
    staff
        .get(&format!("{edit}?inline=studio_part&page=0"))
        .await?
        .expect_status(400);
    app.auth()?
        .set_model_permissions::<Part>(user.id(), &[])
        .await?;
    let mut revoked = user.login().await?;
    revoked.get(&page).await?.expect_status(403);
    let unchanged = revoked.get(&edit).await?.expect_status(200);
    assert!(!unchanged.text()?.contains("inline.studio_part"));
    app.close().await
}
