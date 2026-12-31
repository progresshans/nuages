use books_app::shelves::{Room, Section, Shelf};
use nuages::prelude::*;

#[tokio::test]
async fn library_shelves_keep_room_grants_and_sections_together() -> Result<()> {
    use Permission::*;
    let app = books_app::with_shelves().test().await?;
    let north = app
        .scope(Room::create([Room::LABEL.set("North hall".into())]))
        .await?;
    let south = app
        .scope(Room::create([Room::LABEL.set("South hall".into())]))
        .await?;
    let operator = app
        .test_staff::<Shelf>("curator", &[View, Add, Change])
        .await?;
    let auth = app.auth()?;
    auth.set_model_permissions::<Section>(operator.id(), &[View, Add, Change])
        .await?;
    let mut staff = operator.login().await?;
    let create = "/admin/library/shelf/add/";
    staff.get(create).await?.expect_status(403);
    auth.set_model_permissions::<Room>(operator.id(), &[View])
        .await?;
    let mut staff = operator.login().await?;
    let form = staff
        .get(&format!("{create}?pick=room&q=North"))
        .await?
        .expect_status(200);
    assert!(form.text()?.contains("North hall"));
    assert!(!form.text()?.contains("South hall"));
    assert!(form.text()?.contains("inline.library_section.0.label"));
    staff
        .post_form(create, &[("code", "No room"), ("room", "900")])
        .await?
        .expect_status(422);
    assert_eq!(app.scope(Shelf::count()).await?, 0);
    let key = north.id().to_string();
    let data = &[
        ("code", "A-1"),
        ("room", key.as_str()),
        ("inline.library_section.0.label", "History"),
    ];
    staff.post_form(create, data).await?.expect_status(303);
    let shelf = app.scope(Shelf::one()).await?;
    let section = app.scope(Section::one()).await?;
    assert_eq!(shelf.room.id(), north.id());
    assert_eq!(section.shelf.id(), shelf.id());
    assert_eq!(section.label, "History");
    // Inline creation does not add a second route accepting a raw shelf key.
    staff
        .get("/admin/library/section/")
        .await?
        .expect_status(404);
    staff.get("/api/Section/").await?.expect_status(404);
    let change = format!("/admin/library/shelf/{}/change/", shelf.id());
    let bad = "X".repeat(49);
    let section_key = section.id().to_string();
    let room = south.id().to_string();
    let update = |name| {
        [
            ("version", "1"),
            ("code", "A-2"),
            ("room", room.as_str()),
            ("inline.library_section.0.id", section_key.as_str()),
            ("inline.library_section.0.version", "1"),
            ("inline.library_section.0.label", name),
        ]
    };
    staff
        .post_form(&change, &update(&bad))
        .await?
        .expect_status(422);
    assert_eq!(app.scope(Shelf::one()).await?.code, "A-1");
    assert_eq!(
        app.audit_key::<Shelf>(Shelf::ADMIN_RESOURCE, shelf.id())
            .await?
            .len(),
        1
    );
    staff
        .post_form(&change, &update("Geography"))
        .await?
        .expect_status(303);
    assert_eq!(app.scope(Shelf::one()).await?.room.id(), south.id());
    assert_eq!(app.scope(Section::one()).await?.label, "Geography");
    assert_eq!(
        app.audit_key::<Section>(Section::ADMIN_RESOURCE, section.id())
            .await?
            .len(),
        2
    );
    auth.set_model_permissions::<Room>(operator.id(), &[])
        .await?;
    let mut revoked = operator.login().await?;
    revoked.post_form(create, data).await?.expect_status(403);
    assert_eq!(app.scope(Shelf::count()).await?, 1);
    app.close().await
}
