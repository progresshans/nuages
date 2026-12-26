//! Edits retain arbitrary numbers and use the ordinary row-locking write path.
use super::*;
use serde_json::{Value, json};
mod lookups;

#[derive(Model)]
#[model(name = "capacity.Layout", table = "capacity_layout", scope = event)]
struct Layout {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    event: UuidRef<Event>,
    seats: JsonDocument,
    note: Option<JsonDocument>,
    #[column(private)]
    internal: JsonDocument,
    version: Revision,
}

#[derive(Model)]
#[model(name = "capacity.Settings", table = "capacity_settings")]
struct Settings {
    id: Key<Self>,
    flags: JsonDocument,
}

pub(super) fn register(app: App) -> App {
    app.model::<Layout>().model::<Settings>()
}

pub(super) async fn exercise(app: &Application, event: UuidKey<Event>, engine: &str) -> Result<()> {
    lookups::exercise(app, event, engine).await?;
    let mut tx = app.transaction().await?;
    let c = Layout::cols();
    let seats: JsonDocument = r#"{"row":[{"0":true},{"0":false}],"a.b":1e+300,"$serde_json::private::Number":"42","units":123456789012345678901234567890}"#.parse()?;
    let nil: JsonDocument = "null".parse()?;
    let all = Layout::query();
    tx.scope(event)?;
    let original = tx
        .insert(vec![
            c.seats.set(seats.clone()),
            c.note.set(Some(nil.clone())),
            c.internal.set(nil.clone()),
        ])
        .await?;
    let id = original.id;
    let first = Some(original.version);
    let row = JsonPath::new().key("row").index(0);
    let label = row.clone().key("0");
    assert_eq!(seats.get_path(&label), Some(&json!(true)));
    assert!(seats.get_path(&row.clone().index(0)).is_none());
    let edit = JsonPatch::Set(nil.clone());
    let mut local = seats.clone();
    for path in [
        JsonPath::new().key("missing").key("child"),
        JsonPath::new().key("row").index(2),
        JsonPath::new().key("row").key("0"),
    ] {
        assert!(local.patch(&path, edit.clone()).is_err());
    }
    assert!(local.patch(&JsonPath::new(), JsonPatch::Remove).is_err());
    assert_eq!(local, seats);
    local.patch(&label, JsonPatch::Remove)?;
    assert!(local.get_path(&label).is_none());

    // A hidden document and a forged column must both fail before an edit.
    assert!(matches!(
        tx.patch_json(&all, id, first, c.internal, &label, edit.clone())
            .await,
        Err(Error::Forbidden)
    ));
    let wrong = Column::<Layout, JsonDocument>::__new(c.note.field());
    assert!(matches!(
        tx.patch_json(&all, id, first, wrong, &label, edit.clone())
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.patch_json(
            &all.refine(Filter::none()),
            id,
            first,
            c.seats,
            &label,
            edit.clone()
        )
        .await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        tx.patch_json(&all, id, None, c.seats, &label, edit.clone())
            .await,
        Err(Error::Invalid("version"))
    ));
    let changed = tx
        .patch_json(&all, id, first, c.seats, &label, edit)
        .await?;
    assert_eq!(changed.seats.get_path(&label), Some(&Value::Null));
    assert_eq!(changed.version.get(), 2);
    assert!(matches!(
        tx.patch_json(&all, id, first, c.seats, &row, JsonPatch::Remove)
            .await,
        Err(Error::StaleVersion)
    ));
    let shifted = tx
        .patch_json(
            &all,
            id,
            Some(changed.version),
            c.seats,
            &row,
            JsonPatch::Remove,
        )
        .await?;
    assert_eq!(shifted.seats.get_path(&label), Some(&json!(false)));
    assert_eq!(
        shifted.seats.as_value()["units"].to_string(),
        "123456789012345678901234567890"
    );
    assert_eq!(
        shifted
            .seats
            .get_path(&JsonPath::new().key("a.b"))
            .unwrap()
            .to_string(),
        "1e+300"
    );
    assert_eq!(
        shifted.seats.as_value()["$serde_json::private::Number"],
        "42"
    );

    // JSON null is an existing root in an optional document. SQL NULL is not.
    let root = JsonPath::new();
    let replaced = tx
        .patch_json(
            &all,
            id,
            Some(shifted.version),
            c.note,
            &root,
            JsonPatch::Set(seats.clone()),
        )
        .await?;
    assert_eq!(replaced.note, Some(seats.clone()));
    let empty = tx
        .insert(vec![c.seats.set(seats), c.internal.set(nil.clone())])
        .await?;
    assert!(matches!(
        tx.patch_json(
            &all,
            empty.id,
            Some(empty.version),
            c.note,
            &root,
            JsonPatch::Set(nil)
        )
        .await,
        Err(Error::Invalid("SQL NULL document"))
    ));
    assert_eq!(tx.get(&all, empty.id).await?.version, empty.version);
    tx.commit().await?;

    let mut other = app.transaction().await?;
    let revision = Some(replaced.version);
    assert!(matches!(
        other
            .patch_json(&all, id, revision, c.seats, &label, JsonPatch::Remove)
            .await,
        Err(Error::Forbidden)
    ));
    other.scope(UuidKey::<Event>::new_v4()?)?;
    assert!(matches!(
        other
            .patch_json(&all, id, revision, c.seats, &label, JsonPatch::Remove)
            .await,
        Err(Error::NotFound)
    ));
    other.rollback().await?;
    concurrent_edits(app).await
}

async fn enable(app: &Application, id: Key<Settings>, flag: &str) -> Result<()> {
    let mut tx = app.transaction().await?;
    tx.patch_json(
        &Settings::query(),
        id,
        None,
        Settings::FLAGS,
        &JsonPath::new().key(flag),
        JsonPatch::Set("true".parse()?),
    )
    .await?;
    tx.commit().await
}

async fn concurrent_edits(app: &Application) -> Result<()> {
    let mut tx = app.transaction().await?;
    let id = tx
        .insert(vec![Settings::FLAGS.set("{}".parse()?)])
        .await?
        .id;
    tx.commit().await?;
    let (one, two) = tokio::join!(enable(app, id, "left"), enable(app, id, "right"));
    one?;
    two?;
    let mut tx = app.snapshot().await?;
    let all = Settings::query();
    assert_eq!(
        tx.get(&all, id).await?.flags.as_value(),
        &json!({"left":true,"right":true})
    );
    assert!(matches!(
        tx.patch_json(
            &all,
            id,
            None,
            Settings::FLAGS,
            &JsonPath::new().key("left"),
            JsonPatch::Remove
        )
        .await,
        Err(Error::Forbidden)
    ));
    tx.rollback().await
}
