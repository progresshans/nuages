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
        memory_threshold: storage.memory_threshold,
    };
    files.check_namespace().await?;
    let other = record(random()?)?;
    files.store.create(&other, b"same".to_vec()).await?;
    files.store.acknowledged(&other).await?;
    let attempt = record(random()?)?;
    let mut disk = transfer::Buffer::new(0);
    disk.append(b"same").await?;
    let uploads = Uploads {
        records: vec![attempt.clone(), record(other.key)?],
        data: vec![b"same".to_vec().into(), disk.finish().await?],
        _permit: files.capacity.clone().try_acquire_owned().unwrap(),
    };
    let result = files.stage("bookings", "42", uploads).await;
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM nuages_attachment")
        .fetch_one(&files.pool)
        .await?;
    let first = files.store.read(&attempt).await;
    let existing = files.store.read(&other).await;
    files.store.remove(&other, false).await?;
    files.store.remove(&other, false).await?;
    assert!(matches!(result, Err(Error::Unavailable)));
    assert_eq!(count, 0);
    assert!(matches!(first, Err(Error::Unavailable)));
    assert_eq!(existing?, b"same");
    streamed_roundtrip(&files).await?;
    interrupted(&files).await
}

// The same large transfer runs against the local and S3 providers.
// Neither the publisher nor the receiver can use the small-body branch.
async fn streamed_roundtrip(files: &Files) -> Result<()> {
    use super::transfer::{BLOCK, Buffer};
    let mut payload = Buffer::new(0);
    let mut hash = Sha256::new();
    for index in 0..5 {
        let chunk = vec![index; BLOCK];
        payload.append(&chunk).await?;
        hash.update(&chunk);
    }
    let mut file = record(random()?)?;
    file.size = (5 * BLOCK) as i64;
    file.digest = hash.finalize().into();
    files.store.create(&file, payload.finish().await?).await?;
    files.store.acknowledged(&file).await?;
    let mut stream = files.stream(std::slice::from_ref(&file)).await?;
    let mut hash = Sha256::new();
    let mut total = 0;
    while let Some(chunk) = stream.next_chunk().await? {
        assert!(chunk.len() <= BLOCK);
        total += chunk.len();
        hash.update(chunk);
    }
    assert_eq!(total as i64, file.size);
    assert_eq!(hash.finalize()[..], file.digest);
    assert!(files.store.remove(&file, false).await?);
    Ok(())
}

/// Model a paused writer without relying on wall-clock timing. Drive the
/// exact same provider and reconciliation code on local storage and S3.
async fn interrupted(files: &Files) -> Result<()> {
    let late = record(random()?)?;
    let next = record(random()?)?;
    let batch = files
        .reserve("bookings", "42", vec![late.clone(), next.clone()])
        .await?;
    files.renew(&batch, Some(&late)).await?;
    let expire = |file: &Record| {
        db::query("UPDATE nuages_attachment SET expires_at=0 WHERE id=?").bind(&file.id)
    };
    // The second file was never submitted. Expire it while the first
    // provider call is unresolved. No heartbeat can resurrect this batch.
    expire(&next).execute(&files.pool).await?;
    assert!(matches!(
        files.renew(&batch, None).await,
        Err(Error::Unavailable)
    ));
    assert_eq!(files.cleanup(None).await?, 1);
    assert!(matches!(
        files.publish(&batch, &next, b"same".to_vec()).await,
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        files.store.read(&next).await,
        Err(Error::Unavailable)
    ));

    expire(&late).execute(&files.pool).await?;
    assert_eq!(files.cleanup(None).await?, 0);
    let pending: i64 = db::query_scalar(
        "SELECT COUNT(*) FROM nuages_attachment WHERE publishing=1 AND status='retired'",
    )
    .fetch_one(&files.pool)
    .await?;
    assert_eq!(pending, 1);
    // A different writer owns an object with the same bytes and key.
    // Neither a failed GET nor a digest match authorizes removing it.
    let unrelated = record(late.key)?;
    files.store.create(&unrelated, b"same".to_vec()).await?;
    files.store.acknowledged(&unrelated).await?;
    assert!(matches!(
        files.cleanup(None).await,
        Ok(0) | Err(Error::Unavailable)
    ));
    assert_eq!(files.store.read(&unrelated).await?, b"same");
    assert!(files.store.remove(&unrelated, false).await?);

    // The delayed request finally completes after two cleanup attempts.
    files.store.create(&late, b"same".to_vec()).await?;
    assert_eq!(files.cleanup(None).await?, 1);
    assert_eq!(files.cleanup(None).await?, 0);
    assert!(matches!(
        files.store.read(&late).await,
        Err(Error::Unavailable)
    ));
    Ok(())
}

#[tokio::test]
async fn verified_local_read_rejects_in_place_changes_before_exposing_a_later_block() -> Result<()>
{
    use super::transfer::{BLOCK, Buffer};
    use futures_util::TryStreamExt;
    use std::io::{Seek, SeekFrom, Write};

    let root = tempfile::tempdir()?;
    let store = FileStorage::local().open(root.path())?;
    let mut file = record(random()?)?;
    let bytes = vec![b'x'; 2 * BLOCK + 11];
    file.size = bytes.len() as i64;
    file.digest = Sha256::digest(&bytes).into();
    let mut buffer = Buffer::new(BLOCK);
    for chunk in bytes.chunks(BLOCK) {
        buffer.append(chunk).await?;
    }
    store.create(&file, buffer.finish().await?).await?;
    store.acknowledged(&file).await?;
    let stream = store.chunks(&file, 0).await?.stream(None);
    tokio::pin!(stream);
    assert_eq!(stream.try_next().await?.unwrap(), bytes[..BLOCK]);
    let path = root.path().join("objects").join(hex::encode(file.key));
    let mut changed = std::fs::File::options().write(true).open(path)?;
    changed.seek(SeekFrom::Start(BLOCK as u64))?;
    changed.write_all(b"y")?;
    drop(changed);
    assert!(matches!(stream.try_next().await, Err(Error::Unavailable)));
    assert!(matches!(
        store.chunks(&file, 0).await,
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        store.remove(&file, false).await,
        Err(Error::Unavailable)
    ));
    Ok(())
}
