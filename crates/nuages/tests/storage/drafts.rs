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
