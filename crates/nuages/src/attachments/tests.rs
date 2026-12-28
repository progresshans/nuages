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

async fn fixture(storage: FileStorage, root: &std::path::Path) -> Result<Files> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    sqlx::raw_sql(SCHEMA).execute(&pool).await?;
    let files = Files {
        pool: pool.into(),
        store: storage.open(root)?,
        registrations: Default::default(),
        capacity: Arc::new(Semaphore::new(1)),
        ttl: 60,
        memory_threshold: storage.memory_threshold,
    };
    files.check_namespace().await?;
    Ok(files)
}

async fn collision(storage: FileStorage) -> Result<()> {
    let root = tempfile::tempdir()?;
    let files = fixture(storage, root.path()).await?;
    let other = record(random()?)?;
    files
        .store
        .create(&other, b"same".to_vec(), &files.acquire()?)
        .await?;
    files.store.acknowledged(&other).await?;
    let attempt = record(random()?)?;
    let permit = files.acquire()?;
    let mut disk = transfer::Buffer::new(0, &permit);
    disk.append(axum::body::Bytes::from_static(b"same")).await?;
    let uploads = Uploads {
        records: vec![attempt.clone(), record(other.key)?],
        data: vec![b"same".to_vec().into(), disk.finish().await?],
        permit,
    };
    let result = files.stage("bookings", "42", uploads).await;
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM nuages_attachment")
        .fetch_one(&files.pool)
        .await?;
    let first = files.store.read(&attempt, &files.acquire()?).await;
    let existing = files.store.read(&other, &files.acquire()?).await;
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
    let permit = files.acquire()?;
    let mut payload = Buffer::new(0, &permit);
    let mut hash = Sha256::new();
    for index in 0..5 {
        let chunk = vec![index; BLOCK];
        hash.update(&chunk);
        payload.append(chunk.into()).await?;
    }
    let mut file = record(random()?)?;
    file.size = (5 * BLOCK) as i64;
    file.digest = hash.finalize().into();
    files
        .store
        .create(&file, payload.finish().await?, &permit)
        .await?;
    drop(permit);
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
        files
            .publish(&batch, &next, b"same".to_vec(), &files.acquire()?)
            .await,
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        files.store.read(&next, &files.acquire()?).await,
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
    files
        .store
        .create(&unrelated, b"same".to_vec(), &files.acquire()?)
        .await?;
    files.store.acknowledged(&unrelated).await?;
    assert!(matches!(
        files.cleanup(None).await,
        Ok(0) | Err(Error::Unavailable)
    ));
    assert_eq!(
        files.store.read(&unrelated, &files.acquire()?).await?,
        b"same"
    );
    assert!(files.store.remove(&unrelated, false).await?);

    // The delayed request finally completes after two cleanup attempts.
    files
        .store
        .create(&late, b"same".to_vec(), &files.acquire()?)
        .await?;
    assert_eq!(files.cleanup(None).await?, 1);
    assert_eq!(files.cleanup(None).await?, 0);
    assert!(matches!(
        files.store.read(&late, &files.acquire()?).await,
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
    let files = fixture(FileStorage::local(), root.path()).await?;
    let store = &files.store;
    let permit = files.acquire()?;
    let mut file = record(random()?)?;
    let bytes = vec![b'x'; 2 * BLOCK + 11];
    file.size = bytes.len() as i64;
    file.digest = Sha256::digest(&bytes).into();
    let mut buffer = Buffer::new(BLOCK, &permit);
    for chunk in bytes.chunks(BLOCK) {
        buffer.append(chunk.to_vec().into()).await?;
    }
    store.create(&file, buffer.finish().await?, &permit).await?;
    store.acknowledged(&file).await?;
    let stream = store
        .chunks(&file, 0, &permit)
        .await?
        .stream(permit.clone());
    tokio::pin!(stream);
    assert_eq!(stream.try_next().await?.unwrap(), bytes[..BLOCK]);
    let path = root.path().join("objects").join(hex::encode(file.key));
    let mut changed = std::fs::File::options().write(true).open(path)?;
    changed.seek(SeekFrom::Start(BLOCK as u64))?;
    changed.write_all(b"y")?;
    drop(changed);
    assert!(matches!(stream.try_next().await, Err(Error::Unavailable)));
    assert!(matches!(
        store.chunks(&file, 0, &permit).await,
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        store.remove(&file, false).await,
        Err(Error::Unavailable)
    ));
    Ok(())
}

#[tokio::test]
async fn cancelled_local_publish_keeps_its_slot_until_the_pending_writer_exits() -> Result<()> {
    use std::io::{self, Write};

    let root = tempfile::tempdir()?;
    let files = fixture(FileStorage::local(), root.path()).await?;
    let local = match &files.store {
        provider::Store::Local(local, _) => local,
        #[cfg(feature = "s3")]
        provider::Store::S3(..) => return Err(Error::Internal),
    };
    let file = record(random()?)?;
    let batch = files.reserve("bookings", "42", vec![file.clone()]).await?;
    files.renew(&batch, Some(&file)).await?;
    let (started, waiting) = tokio::sync::oneshot::channel();
    let (resume, blocked) = std::sync::mpsc::channel();
    let mut request = Box::pin(async {
        let permit = files.acquire()?;
        provider::create_local(local, &file, &permit, move |pending| {
            pending.write_all(b"same")?;
            started
                .send(())
                .map_err(|_| io::Error::other("test request gone"))?;
            blocked.recv().map_err(io::Error::other)?;
            Ok(4)
        })
        .await
    });
    tokio::select! {
        ready = waiting => ready.expect("pending writer did not start"),
        result = &mut request => panic!("writer completed before release: {result:?}"),
    }
    drop(request);
    // The request's own guard is gone. The actual file worker, not the
    // JoinHandle, must still hold both the only permit and the file lock.
    let busy = matches!(files.acquire(), Err(Error::Unavailable));
    let locked = matches!(
        files.store.remove(&file, true).await,
        Err(Error::Unavailable)
    );
    resume.send(()).unwrap();
    assert!(busy && locked);
    let next = files.capacity.clone().acquire_owned().await.unwrap();
    drop(next);
    // Cancellation before link publication leaves a recoverable pending
    // file. The operator can reclaim it after expiry and repeat safely.
    db::query("UPDATE nuages_attachment SET expires_at=0 WHERE id=?")
        .bind(&file.id)
        .execute(&files.pool)
        .await?;
    assert_eq!(files.cleanup(None).await?, 1);
    assert_eq!(files.cleanup(None).await?, 0);
    assert_eq!(root.path().join("objects").read_dir()?.count(), 0);
    Ok(())
}
