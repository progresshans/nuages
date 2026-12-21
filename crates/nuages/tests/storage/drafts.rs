use nuages::prelude::*;

#[derive(Model)]
#[model(name = "archive.Note", table = "draft_note")]
struct Note {
    id: Key<Self>,
    title: String,
    #[column(private)]
    internal: Option<String>,
    api_token: Option<String>,
    password_hash: Option<String>,
    payload: Option<JsonDocument>,
    #[column(on_delete = Restrict)]
    parent: Option<Ref<Self>>,
    version: Revision,
}

// The reviewed declaration can be copied onto a model without granting
// creation or update permissions, or recording a schema migration.
#[derive(Model)]
#[model(name = "archive.Note", table = "draft_note")]
#[schema(fields(id, title(read_only), version))]
struct Reviewed {
    id: Key<Self>,
    title: String,
    #[column(private)]
    internal: Option<String>,
    api_token: Option<String>,
    password_hash: Option<String>,
    payload: Option<JsonDocument>,
    #[column(on_delete = Restrict)]
    parent: Option<Ref<Self>>,
    version: Revision,
}

impl Policy for Reviewed {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
}

#[test]
fn draft_is_reviewable_without_exposing_or_migrating_any_columns() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = App::new("Catalog").model::<Note>().project(root.path())?;
    let api = project.describe();
    let draft = project.schema("Note")?;
    assert_eq!(draft, "#[schema(fields(id, title(read_only), version))]");
    assert_eq!(draft, project.schema("archive.Note")?);
    assert!(matches!(project.schema("absent"), Err(Error::NotFound)));
    assert_eq!(project.describe(), api);
    assert!(
        Note::FIELDS
            .iter()
            .all(|f| !f.readable && !f.create && !f.update)
    );
    assert!(std::fs::read_dir(root.path())?.next().is_none());
    project.migrations().make()?;
    let reviewed = App::new("Catalog")
        .mount(Resource::<Reviewed>::new().api("/api/notes/").read_only())
        .project(root.path())?;
    assert!(reviewed.migrations().make()?.is_none());
    assert!(Reviewed::FIELDS.iter().all(|f| !f.create && !f.update));
    assert_eq!(
        reviewed.schema("Note")?,
        "schema!(ReviewedView for Reviewed, fields(id, title, version), read_only);"
    );
    assert!(
        reviewed.describe()["paths"]["/api/notes/"]
            .get("post")
            .is_none()
    );
    Ok(())
}

#[test]
fn draft_never_recovers_a_hidden_or_write_only_value_from_storage() -> Result<()> {
    #[derive(Model)]
    #[model(name = "archive.Summary", table = "draft_summary")]
    #[schema(fields(id, entry, pin(write_only)))]
    struct Summary {
        id: Key<Self>,
        entry: String,
        pin: String,
        additional: String,
    }
    #[derive(Model)]
    #[model(name = "other.Summary", table = "other_summary")]
    struct Alternate {
        id: Key<Self>,
        visible: bool,
    }
    let root = tempfile::tempdir()?;
    let project = App::new("Draft")
        .model::<Summary>()
        .model::<Alternate>()
        .project(root.path())?;
    assert!(matches!(
        project.schema("Summary"),
        Err(Error::MultipleObjects)
    ));
    assert_eq!(
        project.schema("archive.Summary")?,
        "schema!(SummaryView for Summary, fields(id, entry), read_only);"
    );
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn opt_in_read_all_is_read_only_and_filtered_on_the_wire() -> Result<()> {
    #[derive(Model)]
    #[model(name = "archive.Public", table = "dynamic_notes")]
    #[schema(read_all, exclude(draft))]
    struct Public {
        id: Key<Self>,
        title: String,
        draft: String,
        #[column(private)]
        password: String,
        details: Option<JsonDocument>,
        #[column(on_delete=Restrict)]
        related: Option<Ref<Self>>,
        hidden_by_policy: bool,
    }
    impl Policy for Public {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
        fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
            let mut fields = FieldAccess::schema();
            fields.hide(Self::HIDDEN_BY_POLICY);
            fields
        }
        fn can_create(_: &Actor) -> bool {
            true
        }
        fn allows(&self, _: &Actor, _: Action) -> bool {
            true
        }
    }
    let root = tempfile::tempdir()?;
    let db = App::new("Notes").model::<Public>().project(root.path())?;
    db.migrations().make()?;
    db.migration_command("apply").await?;
    let app = db.start().await?;
    let mut tx = app.transaction().await?;
    let id = tx
        .insert(vec![
            Public::TITLE.set("One".into()),
            Public::DRAFT.set("hidden".into()),
            Public::PASSWORD.set("private".into()),
            Public::HIDDEN_BY_POLICY.set(true),
        ])
        .await?
        .id;
    tx.commit().await?;
    app.close().await;
    let site = App::new("Notes")
        .mount(Resource::<Public>::new().api("/notes/"))
        .project(root.path())?;
    assert!(site.migrations().make()?.is_none());
    let spec = site.describe();
    let paths = &spec["paths"];
    assert!(paths["/notes/"].get("post").is_none());
    assert!(paths["/notes/{id}/"].get("patch").is_none());
    assert!(paths["/notes/{id}/"].get("delete").is_none());
    let props = &paths["/notes/{id}/"]["get"]["responses"]["200"]["content"]["application/json"]["schema"]
        ["properties"];
    assert!(props["title"].is_object());
    for name in ["draft", "password", "details", "related"] {
        assert!(props.get(name).is_none());
    }
    let app = site.start().await?;
    let mut c = app.client();
    let path = format!("/notes/{id}/");
    assert_eq!(
        c.get(&path).await?.expect_status(200).json()?,
        serde_json::json!({"id":id.to_string(),"title":"One"})
    );
    c.raw(
        "POST",
        "/notes/",
        &[("Content-Type", "application/json")],
        br#"{"title":"B"}"#,
    )
    .await?
    .expect_status(405);
    app.close().await;
    Ok(())
}
