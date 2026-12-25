//! Force a collision after a successful first object. A randomly generated
//! key will not give repeatable coverage of this boundary through HTTP.
use super::*;
use crate::{db, objects::random};
use sha2::{Digest, Sha256};
use sqlx::sqlite::SqlitePoolOptions;

fn record(key: [u8; 32]) -> Result<Record> {
    Ok(Record {
        id: hex::encode(random::<16>()?),
        key,
        name: "terms.txt".into(),
        slot: "terms".into(),
        size: 4,
        digest: Sha256::digest(b"same").into(),
    })
}

#[tokio::test]
async fn local_collision() -> Result<()> {
    collision(FileStorage::local()).await
}

#[cfg(feature = "s3")]
#[tokio::test]
#[ignore = "requires a private pre-created loopback S3 test bucket"]
async fn s3_collision() -> Result<()> {
    let get = |name| std::env::var(name).map_err(|_| Error::Invalid("loopback S3 fixture"));
    let endpoint = get("NUAGES_TEST_S3_ENDPOINT")?;
    let url = url::Url::parse(&endpoint).map_err(|_| Error::Invalid("S3 test endpoint"))?;
    if !matches!(url.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback()) {
        return Err(Error::Invalid("loopback S3 test endpoint required"));
    }
    let storage = FileStorage::s3(
        &endpoint,
        &get("NUAGES_TEST_S3_BUCKET")?,
        "us-east-1",
        &get("NUAGES_TEST_S3_ACCESS_KEY")?,
        &get("NUAGES_TEST_S3_SECRET_KEY")?,
    )?;
    collision(storage).await
}

async fn collision(storage: FileStorage) -> Result<()> {
    let root = tempfile::tempdir()?;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::raw_sql(SCHEMA).execute(&pool).await?;
    let files = Files {
        pool: pool.into(),
        store: storage.open(root.path())?,
        registrations: Default::default(),
        capacity: Arc::new(Semaphore::new(1)),
        ttl: 60,
    };
    files.check_namespace().await?;
    let other = record(random()?)?;
    files.store.create(&other, b"same".to_vec()).await?;
    let attempt = record(random()?)?;
    let uploads = Uploads {
        records: vec![attempt.clone(), record(other.key)?],
        data: vec![b"same".to_vec(); 2],
        _permit: files.capacity.clone().try_acquire_owned().unwrap(),
    };
    let result = files.stage("bookings", "42", uploads).await;
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM nuages_attachment")
        .fetch_one(&files.pool)
        .await?;
    let first = files.store.read(&attempt).await;
    let existing = files.store.read(&other).await;
    files.store.remove(&other).await?;
    files.store.remove(&other).await?;
    assert!(matches!(result, Err(Error::Unavailable)));
    assert_eq!(count, 0);
    assert!(matches!(first, Err(Error::Unavailable)));
    assert_eq!(existing?, b"same");
    Ok(())
}
