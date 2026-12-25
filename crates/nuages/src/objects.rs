//! Private local storage for both generated images and user documents.
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

use object_store::{local::LocalFileSystem, path::Path as ObjectPath};
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

pub(crate) fn open(root: &Path) -> Result<LocalFileSystem> {
    // LocalFileSystem can follow symlinks. Keep its namespace private and
    // flat, and never turn a client filename or public ID into a storage key.
    let objects = root.join("objects");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    for dir in [root, objects.as_path()] {
        builder.create(dir).map_err(|_| Error::Unavailable)?;
        let metadata = std::fs::symlink_metadata(dir).map_err(|_| Error::Unavailable)?;
        if !metadata.is_dir() {
            return Err(Error::Schema(
                "object storage requires a real directory".into(),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mask = if dir == root { 0o022 } else { 0o077 };
            if metadata.permissions().mode() & mask != 0 {
                return Err(Error::Schema(
                    "object storage requires a private directory".into(),
                ));
            }
        }
    }
    Ok(LocalFileSystem::new_with_prefix(objects)
        .map_err(|_| Error::Unavailable)?
        .with_fsync(true))
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut key = [0; N];
    OsRng
        .try_fill_bytes(&mut key)
        .map_err(|_| Error::Internal)?;
    Ok(key)
}

pub(crate) fn location(key: &[u8]) -> Result<ObjectPath> {
    if key.len() != 32 {
        return Err(Error::Storage);
    }
    Ok(ObjectPath::from(hex::encode(key)))
}

// LocalFileSystem::put may leave its own untracked temporary filename on
// process death. Reserve the exact temporary path from the DB inventory,
// then use object_store for conditional publication, reads and removal.
pub(crate) fn pending(key: &[u8]) -> ObjectPath {
    ObjectPath::from(format!(".nuages-{}.part", hex::encode(Sha256::digest(key))))
}

pub(crate) fn start_write(path: &Path, key: &[u8], size: u64) -> io::Result<File> {
    let mut file = File::create_new(path)?;
    file.try_lock().map_err(io::Error::other)?;
    // An interrupted write cannot match the final digest yet. Keep the
    // private key as an ownership marker beyond the end until all bytes
    // have been written. Truncate it before publishing the object.
    file.seek(SeekFrom::Start(size))?;
    file.write_all(key)?;
    file.rewind()?;
    Ok(file)
}

#[cfg(feature = "images")]
pub(crate) fn recover_write(path: &Path, key: &[u8], size: u64, digest: &[u8]) -> Result<()> {
    if let Some(_lock) = lock_pending(path, key, size, digest)? {
        fs::remove_file(path).map_err(|_| Error::Unavailable)?;
    }
    Ok(())
}

/// Keep the lock while checking or unlinking either name of a staged object.
pub(crate) fn lock_pending(
    path: &Path,
    key: &[u8],
    size: u64,
    digest: &[u8],
) -> Result<Option<File>> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() => (),
        _ => return Err(Error::Unavailable),
    }
    let mut file = File::options()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|_| Error::Unavailable)?;
    file.try_lock().map_err(|_| Error::Unavailable)?;
    let len = file.metadata()?.len();
    let owned = if len == size + 32 {
        let mut marker = [0; 32];
        file.seek(SeekFrom::Start(size))?;
        file.read_exact(&mut marker)?;
        marker.as_slice() == key
    } else if len == size {
        // The process may have stopped after truncation, including between
        // the local store's hard link and removal of the temporary name.
        file_digest(&mut file)?.as_slice() == digest
    } else {
        false
    };
    if !owned {
        return Err(Error::Unavailable);
    }
    Ok(Some(file))
}

// Hash a stream without allocating a second copy of the upload. Use the
// digest API directly so staging and interrupted-file cleanup agree.
pub(crate) fn file_digest(reader: impl std::io::Read) -> std::io::Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    use std::io::{BufRead, BufReader, ErrorKind};
    let mut reader = BufReader::new(reader);
    let mut digest = Sha256::new();
    loop {
        let bytes = match reader.fill_buf() {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            result => result?,
        };
        if bytes.is_empty() {
            return Ok(digest.finalize().into());
        }
        digest.update(bytes);
        let n = bytes.len();
        reader.consume(n);
    }
}
