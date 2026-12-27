//! Check key and document types through the managed application and its
//! historical data runner on the same disposable database as scalar tests.
use crate::{
    App, Application, Error, Project, Result,
    data::{
        DataMigration, Entity, Historical, HistoricalValue, JsonDocument, JsonPatch, JsonPath, Key,
        Migrations, Model, UuidKey, UuidRef, catalog,
    },
    db::{self, Dialect, Pool},
};

#[derive(Model)]
#[model(name = "archive.File", table = "archive_file")]
struct File {
    #[column(native)]
    id: UuidKey<Self>,
    original: JsonDocument,
    #[column(native)]
    payload: Option<JsonDocument>,
}

#[derive(Model)]
#[model(name = "archive.Part", table = "archive_part")]
struct Part {
    #[column(native)]
    id: UuidKey<Self>,
    #[column(native, on_delete = Restrict)]
    file: UuidRef<File>,
    units: i64,
}

#[derive(Model)]
#[model(name = "archive.Mismatch", table = "archive_mismatch")]
struct BadLink {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    file: UuidRef<File>,
}

#[test]
fn foreign_keys_share_their_targets_storage() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let history = Migrations::new(dir.path())
        .model::<File>()
        .model::<BadLink>();
    assert!(matches!(history.make(), Err(Error::Schema(error)) if error.contains("UUID storage")));
    Ok(())
}

async fn seed(mut history: Historical<'_>) -> Result<()> {
    assert!(history.field(File::NAME, "payload")?.native);
    let value: JsonDocument = r#"{"labels":["정리","shelf"],"count":41,"old":null}"#.parse()?;
    let id = history
        .insert(
            File::NAME,
            &[("original", HistoricalValue::Document(value.clone()))],
        )
        .await?;
    let first = history.get(File::NAME, id).await?;
    assert_eq!(first.get("original")?, &HistoricalValue::Document(value));
    assert_eq!(first.get("payload")?, &HistoricalValue::Null);
    let child = history
        .insert(
            Part::NAME,
            &[
                ("file_id", HistoricalValue::Key(id)),
                ("units", HistoricalValue::Integer(1)),
            ],
        )
        .await?;
    assert_eq!(
        history.get(Part::NAME, child).await?.reference("file_id")?,
        Some(id)
    );
    Ok(())
}

pub(super) fn register(app: App) -> App {
    app.model::<File>()
        .model::<Part>()
        .data_migration(DataMigration::new(
            "archive.files",
            1,
            &[File::NAME, Part::NAME],
            |db| Box::pin(seed(db)),
        ))
        .data_migration(DataMigration::convert(
            "archive.payload",
            1,
            File::NAME,
            "original",
            "payload",
        ))
}

pub(super) async fn install(site: &Project, pool: &Pool) -> Result<()> {
    site.migrations().make_data("archive.files", 1)?.unwrap();
    if pool.dialect() == Dialect::Postgres {
        // Prepare the installed table before exercising a dual-written row.
        site.migration_command("apply").await?;
    }
    site.migrations().make_data("archive.payload", 1)?.unwrap();
    if pool.dialect() == Dialect::Postgres {
        return Box::pin(prefilled_jsonb(site.migrations(), pool)).await;
    }
    site.migration_command("apply").await?;
    Ok(())
}

async fn prefilled_jsonb(files: &Migrations, pool: &Pool) -> Result<()> {
    const ID: &str = "9be3f9d8-e585-44b8-8502-1c1957587d92";
    const LEGACY: &str = r#"{"nested":[{"n":1e2,"p":0.12345678901234567890123456789}]}"#;
    const EQUAL: &str = r#"{"nested":[{"p":0.123456789012345678901234567890,"n":100.00}]}"#;
    const OTHER: &str = r#"{"nested":[{"p":0.12345678901234567890123456788,"n":100.00}]}"#;
    let insert = |from: &'static str, to: Option<&'static str>| {
        db::query(
            "INSERT INTO archive_file (id,original,payload) VALUES (CAST(? AS UUID),?,CAST(? AS JSONB))",
        )
        .bind(ID)
        .bind(from)
        .bind(to.map(str::to_owned))
    };
    let remove = || db::query("DELETE FROM archive_file WHERE id=CAST(? AS UUID)").bind(ID);
    let status = pool.migrate(files, "status").await?;
    for (from, to, reason) in [
        (LEGACY, Some(OTHER), "different value"),
        (r#"{"nested":["\u0000"]}"#, Some(EQUAL), "storage range"),
        (r#"{"nested":[1e1000000]}"#, None, "storage range"),
        (
            r#"{"n":1,"n":2}"#,
            Some(r#"{"n":2}"#),
            "invalid source value",
        ),
    ] {
        insert(from, to).execute(pool).await?;
        for operation in ["plan", "apply"] {
            let Err(Error::Schema(message)) = pool.migrate(files, operation).await else {
                panic!("expected a row conflict during {operation}");
            };
            assert!(
                message.contains(ID) && message.contains(reason),
                "{message}"
            );
            assert!(!message.contains("nested"));
            assert_eq!(pool.migrate(files, "status").await?, status);
        }
        remove().execute(pool).await?;
    }

    // JSONB numeric equality differs from arbitrary-precision token equality.
    // Neither a matching target nor the original source should be rewritten.
    insert(LEGACY, Some(EQUAL)).execute(pool).await?;
    let snapshot = || {
        db::query_as::<(String, String)>(
            "SELECT original, CAST(payload AS TEXT) FROM archive_file WHERE id=CAST(? AS UUID)",
        )
        .bind(ID)
    };
    let before = snapshot().fetch_one(pool).await?;
    assert_eq!(before.0, LEGACY);
    assert_ne!(
        before.0.parse::<JsonDocument>()?,
        before.1.parse::<JsonDocument>()?
    );
    pool.migrate(files, "plan").await?;
    pool.migrate(files, "apply").await?;
    assert_eq!(snapshot().fetch_one(pool).await?, before);
    remove().execute(pool).await?;
    Ok(())
}

pub(super) async fn exercise(site: &Project, app: &Application, pool: &Pool) -> Result<()> {
    let catalog = catalog::read(pool).await?;
    let names = |model: &str| {
        catalog[model]
            .columns
            .iter()
            .map(|v| v.data_type.clone())
            .collect::<Vec<_>>()
    };
    let (id, raw, json) = match pool.dialect() {
        Dialect::Postgres => ("uuid", "text", "jsonb"),
        Dialect::MySql => ("varchar", "longtext", "json"),
        Dialect::Sqlite => ("text", "text", "text"),
    };
    assert_eq!(names(File::TABLE), [id, raw, json]);
    assert_eq!(&names(Part::TABLE)[..2], &[id, id]);

    let mut tx = app.transaction().await?;
    let files = File::query();
    let parts = Part::query();
    let file = tx.one(&files).await?;
    let part = tx.one(&parts).await?;
    assert_eq!(file.payload.as_ref(), Some(&file.original));
    assert_eq!(part.file.id(), file.id);
    assert_eq!(tx.keys(&files).await?, [file.id]);
    let edges = tx
        .prefetch(
            &files,
            &[file.id],
            Part::FILE,
            parts.project((Part::ID, Part::UNITS)),
        )
        .await?;
    assert_eq!(edges[&file.id], [(part.id, 1)]);
    assert_eq!(
        tx.set_many(&parts, Part::UNITS, vec![(part.id, 2)]).await?,
        1
    );
    assert_eq!(tx.lock(&parts, part.id).await?.units, 2);

    let count = JsonPath::new().key("count");
    let updated = tx
        .patch_json(
            &files,
            file.id,
            None,
            File::PAYLOAD,
            &count,
            JsonPatch::Set("42".parse()?),
        )
        .await?;
    assert_ne!(updated.payload.as_ref(), Some(&file.original));
    let values = files
        .project((File::ID, File::PAYLOAD.json_path(&count).integer()))
        .all(&mut tx)
        .await?;
    assert_eq!(values, [(file.id, Some(42))]);
    let new = tx
        .insert(vec![
            File::ORIGINAL.set(r#"{"raw":1.12345678901234567890123456789}"#.parse()?),
            File::PAYLOAD.set(Some("null".parse()?)),
        ])
        .await?;
    assert!(new.payload.as_ref().unwrap().as_value().is_null());
    assert_eq!(tx.lock_many(&files, &[file.id, new.id]).await?.len(), 2);
    let clear = tx
        .update(&files, new.id, None, vec![File::PAYLOAD.set(None)])
        .await?;
    assert_eq!(clear.payload, None);
    assert_eq!(clear.original, new.original);
    let invalid = match pool.dialect() {
        Dialect::Postgres => Some(r#"{"nested":{"\u0000":true}}"#),
        Dialect::MySql => Some(r#"{"nested":[1.12345678901234567890123456789]}"#),
        Dialect::Sqlite => None,
    };
    if let Some(text) = invalid {
        assert!(matches!(
            tx.update(
                &files,
                new.id,
                None,
                vec![File::PAYLOAD.set(Some(text.parse()?))]
            )
            .await,
            Err(Error::Validation(_))
        ));
        assert_eq!(tx.get(&files, new.id).await?.payload, None);
    }
    tx.delete(&files, new.id, None).await?;
    tx.commit().await?;
    let impact = serde_json::to_value(site.preview_delete(File::NAME, file.id.into()).await?)?;
    assert_eq!(impact["references"][0]["direct_rows"], 1);
    Ok(())
}
