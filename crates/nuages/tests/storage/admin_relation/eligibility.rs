//! Existing links may remain visible after assignments close. A grant to
//! assign does not override organization membership or target visibility.
use super::*;

pub(super) const IMPORT: Action = Action::named("choice.import");

fn eligible(actor: &Actor) -> Filter<Event> {
    if actor.can("choice.all") {
        Filter::all()
    } else {
        Event::LISTED.eq(true)
    }
}

#[tokio::test]
async fn assignments_follow_the_current_actor_and_the_current_target() -> Result<()> {
    let root = tempfile::tempdir()?;
    let events = Resource::<Event>::new()
        .membership(Event::OFFICE, Member::ACCOUNT, Member::ACTIVE, role)
        .api("/api/{org}/events/");
    let desk = proposals()
        .action(IMPORT, "import", |row| {
            let event = row
                .code
                .as_deref()
                .ok_or(Error::Invalid("missing import"))?
                .parse()?;
            Ok(vec![Proposal::EVENT.set(Some(event))])
        })
        .relation_for(
            Proposal::EVENT,
            Resource::<Event>::new().read_as::<Picker>().page_size(1),
            Event::TITLE,
            eligible,
        )
        .admin(
            Admin::at("/desk/{org}/")
                .column(Proposal::TITLE)
                .column(Proposal::EVENT),
        );
    let project = App::new("Office")
        .accounts(Accounts::username())
        .mount(events)
        .mount(desk)
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let site = project.start().await?;
    let host = site.test_user("host").await?;
    let peer = site.test_user("peer").await?;
    let auth = site.auth()?;
    auth.provision_staff(host.id(), "hosts", "choice.all")
        .await?;
    auth.set_staff(peer.id(), true).await?;
    let owner = Key::<User>::new(host.id())?;
    let (a, _) = office(&site, owner, "A").await?;
    let (b, _) = office(&site, owner, "B").await?;
    let mut tx = site.transaction().await?;
    tx.scope(a)?;
    tx.insert(vec![
        Member::ACCOUNT.set(Ref::new(Key::<User>::new(peer.id())?)),
        Member::ACTIVE.set(true),
        Member::MANAGER.set(true),
    ])
    .await?;
    tx.commit().await?;
    let mut owner = host.login().await?;
    let mut teammate = peer.login().await?;
    let hidden = event(&mut owner, a, "0 Hidden name", true).await?;
    let draft = event(&mut owner, a, "Early draft", false).await?;
    let open = event(&mut owner, a, "Open", true).await?;
    let foreign = event(&mut owner, b, "0 Other office", true).await?;
    let add = format!("/desk/{a}/add/");
    let normal = format!("/forms/{a}/new/");
    let api = format!("/api/{a}/proposals/");
    for path in [&add, &normal] {
        let page = owner.get(path).await?.expect_status(200);
        assert!(page.text()?.contains(&draft));
        let other = teammate.get(path).await?.expect_status(200);
        assert!(other.text()?.contains(&open));
        for forbidden in [&draft, &hidden, &foreign] {
            assert!(!other.text()?.contains(forbidden));
        }
        assert!(!other.text()?.contains("pick=session&amp;page=2"));
    }
    for id in [&foreign, &hidden] {
        owner
            .post_json(&api, json!({"title":"Invalid","session":id}))
            .await?
            .expect_status(422);
    }
    // An application-defined transition derives a key from the existing
    // record. A rejected import must roll back the new key and revision.
    let imported = teammate
        .post_json(&api, json!({"title":"Import","code":draft}))
        .await?
        .expect_status(201)
        .json()?;
    let imported_id = imported["id"].as_str().unwrap();
    let detail = format!("{api}{imported_id}/");
    let action = format!("{detail}import/");
    teammate
        .post_json(&action, json!({"version":1}))
        .await?
        .expect_status(409);
    assert_eq!(teammate.get(&detail).await?.json()?, imported);
    assert_eq!(
        site.audit("choice.proposals", imported_id.parse().unwrap())
            .await?
            .len(),
        1
    );
    let assigned = owner
        .post_json(&action, json!({"version":1}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(assigned["session"], draft);
    let made = owner
        .post_json(&api, json!({"title":"Talk","session":draft}))
        .await?
        .expect_status(201)
        .json()?;
    let id = made["id"].as_str().unwrap();
    let item = format!("{api}{id}/");
    // A reader can see the old link but cannot assign its key.
    assert_eq!(teammate.get(&item).await?.json()?["session"], draft);
    let edit = format!("/forms/{a}/{id}/edit/");
    let picker = teammate.get(&edit).await?.expect_status(200);
    assert!(picker.text()?.contains(r#"value="keep" selected"#));
    assert!(!picker.text()?.contains(&draft));
    teammate
        .patch_json(&item, json!({"version":1,"session":draft}))
        .await?
        .expect_status(422);
    // A once-valid choice changes between search and submit. No saved
    // title, stale option or write-only value may survive this failed edit.
    owner
        .patch_json(
            &format!("/api/{a}/events/{open}/"),
            json!({"version":1,"listed":false}),
        )
        .await?
        .expect_status(200);
    for path in [edit.clone(), format!("/desk/{a}/{id}/change/")] {
        let page = submit(
            &mut teammate,
            &format!("{path}?lang=en"),
            &[
                ("version", "1"),
                ("session", &open),
                ("title", "Unsaved <idea>"),
                ("code", "unpublished-key"),
            ],
            422,
        )
        .await?;
        assert!(
            page.contains("Unsaved &lt;idea&gt;") && page.contains("This choice is unavailable")
        );
        assert!(
            !page.contains("unpublished-key") && !page.contains(&open) && !page.contains(&draft)
        );
    }
    // Removing the grant affects the next authenticated command, not
    // only the next time a selection UI is rendered.
    auth.set_permission("hosts", "choice.all", false).await?;
    let mut revoked = host.login().await?;
    revoked
        .patch_json(&item, json!({"version":1,"session":draft,"title":"Bad"}))
        .await?
        .expect_status(422);
    assert_eq!(revoked.get(&item).await?.json()?, made);
    assert_eq!(
        site.audit("choice.proposals", id.parse().unwrap())
            .await?
            .len(),
        1
    );
    let retained = teammate
        .patch_json(&item, json!({"version":1,"title":"Saved"}))
        .await?
        .expect_status(200);
    assert_eq!(retained.json()?["session"], draft);
    let logs = site.audit("choice.proposals", id.parse().unwrap()).await?;
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[1].fields, ["title"]);
    assert_eq!(logs[1].request_id, retained.header("x-request-id").unwrap());
    site.close().await;
    Ok(())
}
