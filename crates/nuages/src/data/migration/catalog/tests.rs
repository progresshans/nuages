use super::*;
use crate::App;
use std::path::Path;

mod managed;
mod native;
mod types;

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    root: &Path,
) -> Result<()> {
    let key = match pool.dialect() {
        Dialect::Sqlite => "INTEGER PRIMARY KEY AUTOINCREMENT",
        Dialect::Postgres => "BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY",
        Dialect::MySql => "BIGINT AUTO_INCREMENT PRIMARY KEY",
    };
    for sql in [
        format!("CREATE TABLE legacy_publisher (id {key}, code VARCHAR(28) NOT NULL UNIQUE)"),
        format!(
            "CREATE TABLE legacy_book (id {key}, publisher_id BIGINT, title VARCHAR(80) NOT NULL,
            memo TEXT, stock BIGINT NOT NULL DEFAULT 99,
            UNIQUE(publisher_id,title),
            FOREIGN KEY (publisher_id) REFERENCES legacy_publisher(id) ON DELETE SET NULL)"
        ),
        "CREATE INDEX legacy_title ON legacy_book(title)".into(),
        "CREATE INDEX newest_stock ON legacy_book(stock DESC)".into(),
        "INSERT INTO legacy_book(title) VALUES ('not-in-the-draft')".into(),
        format!("CREATE TABLE ambiguous_value (id {key}, score NUMERIC(10,4) NOT NULL)"),
        format!(
            "CREATE TABLE binary_measure (id {key}, reading {} NOT NULL, payload {})",
            if pool.dialect() == Dialect::Sqlite {
                "REAL"
            } else {
                "DOUBLE PRECISION"
            },
            if pool.dialect() == Dialect::Postgres {
                "BYTEA"
            } else {
                "BLOB"
            }
        ),
        "CREATE TABLE alternative_key (code VARCHAR(16) PRIMARY KEY)".into(),
        format!("CREATE TABLE nuages_internal (id {key}, token VARCHAR(80))"),
    ] {
        db::query(sql).execute(pool).await?;
    }
    if pool.dialect() != Dialect::MySql {
        db::query("CREATE UNIQUE INDEX binary_only ON binary_measure(payload)")
            .execute(pool)
            .await?;
        db::query("CREATE INDEX binary_pair ON binary_measure(reading,payload)")
            .execute(pool)
            .await?;
    }
    let project = base().project(root)?;
    crate::data::sql::exercise(&project).await?;
    let catalog = read(pool).await?;
    let t = &catalog["legacy_book"];
    assert_eq!(t.columns[0].primary_key, Some(1));
    assert!(t.columns[0].identity && !t.columns[0].nullable);
    assert!(t.columns[1].nullable);
    assert_eq!(t.columns[2].max_len, Some(80));
    assert!(t.columns[4].has_default);
    assert!(
        t.indexes
            .iter()
            .any(|i| i.plain && i.unique && i.columns == ["publisher_id", "title"])
    );
    assert!(t.indexes.iter().any(|i| !i.plain && i.columns == ["stock"]));
    assert_eq!(t.references[0].on_delete, "SET NULL");
    let draft = project.inspect_db(&[]).await?;
    for part in [
        "pub struct BinaryMeasure",
        "pub reading: f64",
        "pub payload: Option<Binary>",
        "pub struct LegacyBook",
        "pub struct LegacyPublisher",
        "pub id: Key<Self>",
        "pub publisher: Option<Ref<LegacyPublisher>>",
        "on_delete = SetNull",
        "pub memo: Option<String>",
        "max_len = 80",
        "unique(publisher, title)",
        "index(title)",
        "unique(code)",
    ] {
        assert!(draft.source.contains(part), "{part}: {draft:?}");
    }
    for absent in [
        "nuages_internal",
        "not-in-the-draft",
        "index(stock)",
        "99",
        "#[schema",
        "AlternativeKey",
        "AmbiguousValue",
    ] {
        assert!(!draft.source.contains(absent), "{draft:?}");
    }
    if pool.dialect() != Dialect::MySql {
        assert_eq!(
            draft
                .warnings
                .iter()
                .filter(|w| w.contains("omitted an index on binary data"))
                .count(),
            2
        );
        assert!(
            !draft.source.contains("unique(payload)")
                && !draft.source.contains("index(reading, payload)")
        );
    }
    assert!(draft.warnings.iter().any(|w| w.contains("ambiguous_value")));
    assert!(draft.warnings.iter().any(|w| w.contains("alternative_key")));
    assert!(
        draft
            .warnings
            .iter()
            .any(|w| w.contains("stock") && w.contains("default"))
    );
    assert!(draft.warnings.iter().any(|w| w.contains("index")));
    let selected = project
        .inspect_db(&["binary_measure", "legacy_publisher", "legacy_book"])
        .await?;
    let reversed = project
        .inspect_db(&["legacy_book", "legacy_publisher", "binary_measure"])
        .await?;
    assert_eq!(selected.source, draft.source);
    assert_eq!(reversed.source, selected.source);
    assert_eq!(reversed.warnings, selected.warnings);
    let book = project.inspect_db(&["legacy_book"]).await?;
    assert!(!book.source.contains("LegacyPublisher"));
    assert!(book.source.contains("pub publisher_id: Option<i64>"));
    assert!(book.warnings.iter().any(|w| w.contains("foreign key")));
    for invalid in ["no_such_table", "nuages_internal", "bad name", "t\n{}"] {
        assert!(project.inspect_db(&[invalid]).await.is_err());
    }
    assert!(!root.join("migrations").exists());
    assert_eq!(
        db::query_scalar::<String>("SELECT title FROM legacy_book")
            .fetch_one(pool)
            .await?,
        "not-in-the-draft"
    );
    if pool.dialect() == Dialect::Postgres {
        db::query("CREATE TABLE legacy_counter(id SERIAL PRIMARY KEY, delta SMALLINT, maximum INTEGER NOT NULL)").execute(pool).await?;
        let draft = project.inspect_db(&["legacy_counter"]).await?;
        assert!(draft.source.contains("pub delta: Option<i64>"));
        assert!(draft.source.contains("pub maximum: i64"));
        db::query("INSERT INTO legacy_counter(delta, maximum) VALUES (-32768, 2147483647), (NULL, -2147483648)").execute(pool).await?;
        let rows =
            db::query("SELECT id, delta, maximum, 1.5::numeric FROM legacy_counter ORDER BY id")
                .fetch_all(pool)
                .await?;
        assert_eq!(rows[0].try_get::<i64>("id")?, 1);
        assert_eq!(rows[0].try_get::<Option<i64>>(1)?, Some(-32768));
        assert_eq!(rows[0].try_get::<i64>(2)?, 2147483647);
        assert_eq!(rows[1].try_get::<Option<i64>>("delta")?, None);
        assert_eq!(rows[1].try_get::<i64>("maximum")?, -2147483648);
        assert!(rows[0].try_get::<i64>(3).is_err());
    }
    types::exercise(pool, &project).await?;
    native::exercise(pool, &project).await?;
    super::existing::tests::exercise(pool, base, root, &project).await?;
    if pool.dialect() != Dialect::Sqlite {
        managed::exercise(pool, base, root).await?;
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn native_fields_keep_portable_units_on_sqlite() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 1, db::Open::Apply)
        .await?;
    managed::exercise(&pool, &|| App::new("Native"), root.path()).await?;
    pool.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn draft_existing_tables_without_installing() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 1, db::Open::Apply)
        .await?;
    exercise(&pool, &|| App::new("Catalog"), root.path()).await?;
    pool.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn composite_catalog_drafts_reject_unsupported_members_and_preserve_payloads() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 1, db::Open::Apply)
        .await?;
    for sql in [
        "CREATE TABLE bad_blob (part BLOB NOT NULL, seq INTEGER NOT NULL, PRIMARY KEY(part,seq))",
        "CREATE TABLE bad_float (part REAL NOT NULL, seq INTEGER NOT NULL, PRIMARY KEY(part,seq))",
        "CREATE TABLE bad_null (part TEXT, seq INTEGER NOT NULL, PRIMARY KEY(part,seq))",
        "CREATE TABLE specimen (id INTEGER NOT NULL UNIQUE, group_no INTEGER NOT NULL, reading REAL NOT NULL, packet BLOB, PRIMARY KEY(group_no,id))",
        "CREATE INDEX idx_packet ON specimen(packet)",
        "CREATE TABLE tag (id INTEGER PRIMARY KEY, specimen_id INTEGER NOT NULL REFERENCES specimen(id))",
    ] {
        db::query(sql).execute(&pool).await?;
    }
    let project = App::new("Archive").project(root.path())?;
    let draft = project.inspect_db(&[]).await?;
    let table = |name: &str| {
        draft
            .tables
            .iter()
            .find(|t| t.table.as_deref() == Some(name))
            .unwrap()
    };
    for bad in ["bad_blob", "bad_float", "bad_null"] {
        assert_eq!(table(bad).status, DraftStatus::Skipped);
        assert_eq!(table(bad).issue.unwrap().code, "primary_key");
    }
    assert_eq!(table("specimen").status, DraftStatus::Generated);
    assert!(draft.source.contains("primary_key(group_no, id)"));
    assert!(draft.source.contains("pub reading: f64"));
    assert!(draft.source.contains("pub packet: Option<Binary>"));
    assert!(!draft.source.contains("index(packet)"));
    assert!(draft.source.contains("pub specimen_id: i64"));
    assert!(!draft.source.contains("Ref<Specimen>"));
    pool.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn read_only_external_file_and_safe_identifiers() -> Result<()> {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let root = tempfile::tempdir()?;
    let path = root.path().join("existing.sqlite3");
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let project = App::new("Catalog")
        .database_url(&url)
        .project(root.path())?;
    assert!(project.inspect_db(&[]).await.is_err());
    assert!(!path.exists());
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await?;
    sqlx::raw_sql(r#"CREATE TABLE root_entry(id INTEGER PRIMARY KEY, label TEXT DEFAULT 'do not print');
        CREATE TABLE root__entry(id INTEGER PRIMARY KEY, entry_id INTEGER NOT NULL REFERENCES root_entry ON DELETE CASCADE);
        CREATE TABLE root_entry_create(id INTEGER PRIMARY KEY, title TEXT NOT NULL);
        CREATE TABLE bad_alias(id INTEGER PRIMARY KEY, "type" TEXT);
        CREATE TABLE "bad-name" (id INTEGER PRIMARY KEY, x TEXT);
        CREATE TABLE injected (id INTEGER PRIMARY KEY, "a
        fn injected() {}" TEXT);
        CREATE TABLE derived_value (id INTEGER PRIMARY KEY, calculated INTEGER AS (id * 2));
        CREATE INDEX filtered ON root_entry(label) WHERE label IS NOT NULL;
        CREATE INDEX expression ON root_entry(lower(label));
        CREATE VIEW broken AS SELECT * FROM missing_table;
        "#).execute(&mut connection).await?;
    connection.close().await?;
    let original = std::fs::read(&path)?;
    let draft = project.inspect_db(&[]).await?;
    assert!(draft.source.contains("on_delete = Cascade"));
    assert!(draft.source.contains("pub struct RootEntry2"));
    assert!(draft.source.contains("pub struct RootEntryCreate2"));
    assert_eq!(draft.source.matches("#[derive(Model)]").count(), 3);
    assert!(!draft.source.contains("index(label)"));
    for danger in ["do not print", "fn injected", "bad-name", "calculated"] {
        assert!(!draft.source.contains(danger));
    }
    assert!(
        !draft
            .warnings
            .iter()
            .any(|w| w.contains("do not print") || w.contains('\n'))
    );
    let output = serde_json::to_string(&draft)?;
    for hidden in ["do not print", "fn injected", "bad-name"] {
        assert!(!output.contains(hidden));
    }
    assert_eq!(std::fs::read(&path)?, original);
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    Ok(())
}
