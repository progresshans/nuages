//! Stage only declared bytes, then publish the entire tree with an
//! exclusive directory rename. An existing target is never opened.
use std::{
    fs::{File, Permissions},
    io::{self, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
};

use rustix::{
    fs::{self, Mode, OFlags, RenameFlags},
    io::Errno,
};

use super::{Assets, Error, Result, portable};

fn open_directory(parent: &File, name: &std::ffi::OsStr) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    Ok(fs::openat(parent, name, flags, Mode::empty())?.into())
}

fn write(staging: &File, path: &str, contents: &[u8]) -> Result<()> {
    let mut parent = staging.try_clone()?;
    let mut parts = path.split('/').peekable();
    while let Some(name) = parts.next() {
        if !portable(name) {
            return Err(Error::Internal);
        }
        if parts.peek().is_none() {
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let fd = fs::openat(&parent, name, flags, Mode::from_raw_mode(0o644))
                .map_err(io::Error::from)?;
            let mut file = File::from(fd);
            file.write_all(contents)?;
            file.sync_all()?;
            return Ok(());
        }
        match fs::mkdirat(&parent, name, Mode::from_raw_mode(0o755)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(e) => return Err(Error::Io(e.into())),
        }
        // Walk one component per descriptor. Never follow a link even if
        // the filesystem changes while another asset is being written.
        parent = open_directory(&parent, name.as_ref())?;
    }
    Err(Error::Internal)
}

pub(super) fn publish(assets: &Assets, root: &Path, directory: &str) -> Result<usize> {
    let root = root.canonicalize()?;
    let parent = File::open(&root)?;
    let stage = tempfile::Builder::new()
        .prefix(".nuages-assets-")
        .rand_bytes(24)
        .permissions(Permissions::from_mode(0o755))
        .tempdir_in(root)?;
    let name = stage.path().file_name().ok_or(Error::Internal)?;
    let staging = open_directory(&parent, name)?;
    for file in assets.0.values() {
        let relative = file.url.strip_prefix("/static/").ok_or(Error::Internal)?;
        write(&staging, relative, file.bytes)?;
    }

    // Do not publish or recursively clean an unexpected replacement.
    let expected = staging.metadata()?;
    let actual = std::fs::symlink_metadata(stage.path())?;
    if (actual.dev(), actual.ino()) != (expected.dev(), expected.ino()) {
        let _ = stage.keep();
        return Err(Error::Invalid("collectstatic staging directory changed"));
    }
    match fs::renameat_with(&parent, name, &parent, directory, RenameFlags::NOREPLACE) {
        Ok(()) => {
            // The old temporary name no longer belongs to this command.
            let _ = stage.keep();
            Ok(assets.0.len())
        }
        Err(Errno::EXIST | Errno::NOTEMPTY) => {
            Err(Error::Invalid("collectstatic output already exists"))
        }
        Err(Errno::NOSYS | Errno::OPNOTSUPP | Errno::INVAL) => Err(Error::Invalid(
            "this filesystem does not support atomic no-replace collection",
        )),
        Err(e) => Err(Error::Io(e.into())),
    }
}
