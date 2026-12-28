use std::{
    io::{self, Read, Write},
    path::Path,
};

use futures_util::TryStreamExt;
use object_store::{ObjectStore, ObjectStoreExt, local::LocalFileSystem};
use sha2::{Digest, Sha256};

use super::{
    Record,
    transfer::{Buffer, Chunks, Payload, Permit, disk_io},
};
#[cfg(feature = "s3")]
mod remote;
use crate::{Error, Result, objects};

/// Application-wide document storage. The default is a private local
/// directory. Document limits are set separately on each attachment slot.
pub struct FileStorage {
    pub(super) staging_ttl_secs: u32,
    pub(super) max_concurrent: u16,
    pub(super) memory_threshold: usize,
    #[cfg(feature = "s3")]
    remote: Option<Remote>,
}

impl Default for FileStorage {
    fn default() -> Self {
        Self {
            staging_ttl_secs: 3600,
            max_concurrent: 4,
            memory_threshold: 256 * 1024,
            #[cfg(feature = "s3")]
            remote: None,
        }
    }
}

impl FileStorage {
    #[cfg(all(feature = "sqlite", feature = "s3"))]
    pub(crate) fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    pub fn local() -> Self {
        Self::default()
    }

    /// Use a dedicated, private, path-style S3-compatible bucket. Only
    /// loopback IP addresses can opt out of TLS. Credentials are never
    /// persisted in the schema, object inventory or route metadata.
    #[cfg(feature = "s3")]
    pub fn s3(
        endpoint: &str,
        bucket: &str,
        region: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Result<Self> {
        use url::{Host, Url};
        let invalid = || Error::Schema("invalid S3 attachment configuration".into());
        let url = Url::parse(endpoint).map_err(|_| invalid())?;
        let local = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        if !(url.scheme() == "https" || local && url.scheme() == "http")
            || url.host().is_none()
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || [bucket, region, access_key, secret_key]
                .iter()
                .any(|s| s.trim().is_empty())
            || !bucket
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            || bucket.starts_with('.')
            || bucket.ends_with('.')
            || bucket.contains("..")
        {
            return Err(invalid());
        }
        Ok(Self {
            remote: Some(Remote {
                endpoint: url.as_str().trim_end_matches('/').into(),
                bucket: bucket.into(),
                region: region.into(),
                access_key: access_key.into(),
                secret_key: secret_key.into(),
            }),
            ..Self::default()
        })
    }

    /// The grace period for interrupted uploads and cleanup claims.
    pub fn staging_ttl_secs(mut self, seconds: u32) -> Self {
        self.staging_ttl_secs = seconds;
        self
    }

    /// Maximum concurrent document uploads and downloads per app instance.
    pub fn max_concurrent(mut self, count: u16) -> Self {
        self.max_concurrent = count;
        self
    }

    /// In-memory payload allowance per upload request and per streamed
    /// download. Larger data uses temporary storage. Zero always spills.
    /// This does not change an attachment slot's accepted size or count.
    pub fn memory_threshold_bytes(mut self, bytes: usize) -> Self {
        self.memory_threshold = bytes;
        self
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if self.max_concurrent == 0 || self.staging_ttl_secs == 0 {
            return Err(Error::Schema(
                "invalid attachment concurrency or lifetime".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn open(&self, root: &Path) -> Result<Store> {
        #[cfg(feature = "s3")]
        if let Some(config) = &self.remote {
            use object_store::{RetryConfig, aws::AmazonS3Builder};
            let client = AmazonS3Builder::new()
                .with_endpoint(&config.endpoint)
                .with_allow_http(config.endpoint.starts_with("http://"))
                .with_bucket_name(&config.bucket)
                .with_region(&config.region)
                .with_access_key_id(&config.access_key)
                .with_secret_access_key(&config.secret_key)
                .with_virtual_hosted_style_request(false)
                .with_disable_bulk_delete(true)
                .with_retry(RetryConfig {
                    max_retries: 0,
                    ..Default::default()
                })
                .build()
                .map_err(|_| Error::Schema("could not configure S3 attachments".into()))?;
            let namespace = format!("{}/{}", config.endpoint, config.bucket);
            return Ok(Store::S3(
                Box::new(remote::S3::new(client, &namespace, &config.region)?),
                hex::encode(Sha256::digest(namespace.as_bytes())),
            ));
        }
        let store = objects::open(root)?;
        Ok(Store::Local(store, local_namespace(root)?))
    }
}

// A restored store must keep working at a different filesystem path. Install
// the complete marker without overwriting a concurrent starter's identity.
fn local_namespace(root: &Path) -> Result<String> {
    let path = root.join("store-id");
    if std::fs::symlink_metadata(&path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        let mut marker = tempfile::NamedTempFile::new_in(root)?;
        marker.write_all(&objects::random::<16>()?)?;
        marker.as_file().sync_all()?;
        match marker.persist_noclobber(&path) {
            Ok(_) => {
                #[cfg(unix)]
                std::fs::File::open(root)?.sync_all()?;
            }
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.error.into()),
        }
    }
    let metadata = std::fs::symlink_metadata(&path)?;
    let mut id = [0; 16];
    if !metadata.is_file() || metadata.len() != id.len() as u64 {
        return Err(Error::Schema(
            "invalid local attachment store identity".into(),
        ));
    }
    std::fs::File::open(path)?.read_exact(&mut id)?;
    Ok(format!("local-{}", hex::encode(id)))
}

#[cfg(feature = "s3")]
struct Remote {
    endpoint: String,
    bucket: String,
    region: String,
    access_key: String,
    secret_key: String,
}

pub(super) enum Store {
    Local(LocalFileSystem, String),
    #[cfg(feature = "s3")]
    S3(Box<remote::S3>, String),
}

#[cfg(feature = "s3")]
const OWNER: object_store::Attribute =
    object_store::Attribute::Metadata(std::borrow::Cow::Borrowed("nuages-id"));

fn created(result: object_store::Result<()>) -> Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(object_store::Error::AlreadyExists { .. }) => Err(Error::Duplicate),
        Err(_) => Err(Error::Unavailable),
    }
}

pub(super) async fn create_local(
    store: &LocalFileSystem,
    file: &Record,
    permit: &Permit,
    write: impl FnOnce(&mut std::fs::File) -> io::Result<u64> + Send + 'static,
) -> Result<()> {
    let key = file.key;
    let path = objects::location(&key)?;
    let scratch = objects::pending(&key);
    let local = store
        .path_to_filesystem(&scratch)
        .map_err(|_| Error::Unavailable)?;
    let size = file.size as u64;
    // The worker owns admission while copying and syncing. The resulting
    // lock and permit move together into the conditional publication task.
    let publication = permit.clone();
    let locked = disk_io(permit, move || {
        let mut pending = objects::start_write(&local, &key, size)?;
        if write(&mut pending)? != size {
            return Err(io::Error::other("short attachment write"));
        }
        pending.set_len(size)?;
        pending.sync_all()?;
        Ok((pending, publication))
    })
    .await?;
    let store = store.clone();
    let result = tokio::spawn(async move {
        let result = store.copy_if_not_exists(&scratch, &path).await;
        if matches!(result, Err(object_store::Error::AlreadyExists { .. })) {
            let _ = store.delete(&scratch).await;
        }
        drop(locked);
        result
    })
    .await
    .map_err(|_| Error::Internal)?;
    created(result)
}

impl Store {
    pub(super) fn namespace(&self) -> &str {
        match self {
            Self::Local(_, name) => name,
            #[cfg(feature = "s3")]
            Self::S3(_, name) => name,
        }
    }

    fn local(&self) -> Option<&LocalFileSystem> {
        match self {
            Self::Local(local, _) => Some(local),
            #[cfg(feature = "s3")]
            Self::S3(..) => None,
        }
    }

    #[cfg(feature = "s3")]
    fn is_remote(&self) -> bool {
        self.local().is_none()
    }

    fn client(&self) -> &dyn ObjectStore {
        match self {
            Self::Local(local, _) => local,
            #[cfg(feature = "s3")]
            Self::S3(s3, _) => &s3.client,
        }
    }

    /// A reported collision leaves a different owner's object in place.
    /// Its key must also be excluded from subsequent reconciliation.
    pub(super) async fn create(
        &self,
        file: &Record,
        bytes: impl Into<Payload>,
        permit: &Permit,
    ) -> Result<()> {
        let payload = bytes.into();
        match self {
            Self::Local(store, _) => {
                create_local(store, file, permit, move |pending| {
                    payload.write_to(pending)
                })
                .await?;
            }
            #[cfg(feature = "s3")]
            Self::S3(s3, _) => {
                let path = objects::location(&file.key)?;
                match payload {
                    Payload::Memory(bytes) => {
                        let mut options =
                            object_store::PutOptions::from(object_store::PutMode::Create);
                        options.attributes.insert(OWNER, file.id.clone().into());
                        created(
                            s3.client
                                .put_opts(&path, bytes.into(), options)
                                .await
                                .map(|_| ()),
                        )?;
                    }
                    data @ Payload::Disk(_) => {
                        s3.put_stream(&path, file, data, permit).await?;
                    }
                }
            }
        }
        // Verify that remote storage really made the declared bytes and
        // identity visible before replacing any existing attachment.
        #[cfg(feature = "s3")]
        if self.is_remote() && !self.verified(file).await? {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    async fn fetch(&self, file: &Record) -> Result<Option<object_store::GetResult>> {
        let path = objects::location(&file.key)?;
        if let Some(store) = self.local() {
            let local = store
                .path_to_filesystem(&path)
                .map_err(|_| Error::Unavailable)?;
            match tokio::fs::symlink_metadata(local).await {
                Ok(meta) if meta.is_file() => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                _ => return Err(Error::Unavailable),
            }
        }
        let result = match self.client().get(&path).await {
            Ok(result) => result,
            Err(object_store::Error::NotFound { .. }) => return Ok(None),
            Err(_) => return Err(Error::Unavailable),
        };
        #[cfg(feature = "s3")]
        if self.is_remote()
            && result.attributes.get(&OWNER).map(|v| v.as_ref()) != Some(file.id.as_str())
        {
            return Err(Error::Unavailable);
        }
        let size = usize::try_from(file.size).map_err(|_| Error::Storage)?;
        if size == 0 || result.meta.size != size as u64 || result.range != (0..size as u64) {
            return Err(Error::Unavailable);
        }
        Ok(Some(result))
    }

    // Verify the whole object before exposing it. Cleanup and post-PUT
    // verification use the same checks, without retaining any payload.
    async fn consume(
        file: &Record,
        result: object_store::GetResult,
        mut buffer: Option<&mut Buffer>,
    ) -> Result<()> {
        let mut remaining = file.size as usize;
        let mut stream = result.into_stream();
        let mut digest = Sha256::new();
        while let Some(chunk) = stream.try_next().await.map_err(|_| Error::Unavailable)? {
            remaining = remaining
                .checked_sub(chunk.len())
                .ok_or(Error::Unavailable)?;
            digest.update(&chunk);
            if let Some(buffer) = &mut buffer {
                buffer.append(chunk).await?;
            }
        }
        if remaining != 0 || digest.finalize()[..] != file.digest {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    async fn verified(&self, file: &Record) -> Result<bool> {
        let Some(result) = self.fetch(file).await? else {
            return Ok(false);
        };
        Self::consume(file, result, None).await?;
        Ok(true)
    }

    pub(super) async fn read(&self, file: &Record, permit: &Permit) -> Result<Vec<u8>> {
        let result = self.fetch(file).await?.ok_or(Error::Unavailable)?;
        let mut buffer = Buffer::new(usize::MAX, permit);
        Self::consume(file, result, Some(&mut buffer)).await?;
        match buffer.finish().await? {
            Payload::Memory(bytes) => Ok(bytes),
            Payload::Disk(_) => Err(Error::Internal),
        }
    }

    pub(super) async fn chunks(
        &self,
        file: &Record,
        threshold: usize,
        permit: &Permit,
    ) -> Result<Chunks> {
        let result = self.fetch(file).await?.ok_or(Error::Unavailable)?;
        let size = file.size as usize;
        #[cfg(not(target_arch = "wasm32"))]
        if self.local().is_some() && size > threshold {
            let object_store::GetResultPayload::File(handle, _) = result.payload else {
                return Err(Error::Unavailable);
            };
            return Chunks::local(handle, file, threshold, permit).await;
        }
        let mut buffer = Buffer::new(threshold, permit);
        Self::consume(file, result, Some(&mut buffer)).await?;
        Ok(Chunks::new(buffer.finish().await?, size))
    }

    pub(super) async fn acknowledged(&self, file: &Record) -> Result<()> {
        if let Some(local) = self.local() {
            local
                .delete(&objects::pending(&file.key))
                .await
                .map_err(|_| Error::Unavailable)?;
        }
        Ok(())
    }

    /// Missing is conclusive only for an acknowledged write. A lost PUT
    /// response can precede the object becoming visible by an arbitrary time.
    pub(super) async fn remove(&self, file: &Record, publishing: bool) -> Result<bool> {
        let mut pending = None;
        if let Some(store) = self.local() {
            let scratch = store
                .path_to_filesystem(&objects::pending(&file.key))
                .map_err(|_| Error::Unavailable)?;
            let target = store
                .path_to_filesystem(&objects::location(&file.key)?)
                .map_err(|_| Error::Unavailable)?;
            let (key, size, digest) = (file.key, file.size as u64, file.digest);
            pending = tokio::task::spawn_blocking(move || {
                let pending = objects::lock_pending(&scratch, &key, size, &digest)?;
                if publishing && let Some(lock) = &pending {
                    // A rejected conditional create can leave an unrelated
                    // target, even one whose contents match exactly.
                    verify_link(lock, &target)?;
                }
                Ok::<_, Error>(pending)
            })
            .await
            .map_err(|_| Error::Internal)??;
            if publishing && pending.is_none() {
                return Ok(false);
            }
        }
        let found = self.verified(file).await?;
        if found {
            match self.client().delete(&objects::location(&file.key)?).await {
                Ok(()) | Err(object_store::Error::NotFound { .. }) => (),
                Err(_) => return Err(Error::Unavailable),
            }
        }
        if pending.is_some() {
            self.client()
                .delete(&objects::pending(&file.key))
                .await
                .map_err(|_| Error::Unavailable)?;
        }
        Ok(found || pending.is_some())
    }
}

fn verify_link(lock: &std::fs::File, path: &Path) -> Result<()> {
    let metadata = match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(meta) if meta.is_file() => meta,
        _ => return Err(Error::Unavailable),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let source = lock.metadata()?;
        if source.dev() == metadata.dev() && source.ino() == metadata.ino() {
            return Ok(());
        }
    }
    #[cfg(not(unix))]
    let _ = (lock, metadata);
    Err(Error::Unavailable)
}
