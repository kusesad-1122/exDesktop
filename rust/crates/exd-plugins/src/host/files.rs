//! Descriptor-relative I/O for scoped, regular files.
use std::path::Path;

use super::{HostContext, HostFailure, HostOutcome};

#[cfg(unix)]
pub(super) fn access(
    context: &HostContext,
    root: &Path,
    protected: &Path,
    relative: &Path,
    write: Option<&str>,
) -> HostOutcome {
    use std::{
        fs::File,
        io::{Read, Write},
        path::Component,
    };

    use rustix::{
        fs::{self, AtFlags, FileType, Mode, OFlags},
        io::Errno,
    };

    use super::HOST_BODY_LIMIT;

    const DIR: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    const FILE: OFlags = OFlags::NOFOLLOW
        .union(OFlags::CLOEXEC)
        .union(OFlags::NONBLOCK);

    if !context.is_current() {
        return Err(HostFailure::StaleContext);
    }
    let boundary = |_| HostFailure::FileBoundary;
    let mut parent = fs::open("/", DIR, Mode::empty()).map_err(boundary)?;
    let (Some(basename), Some(directory)) = (relative.file_name(), relative.parent()) else {
        return Err(HostFailure::FileBoundary);
    };
    if !root.is_absolute() || relative.is_absolute() {
        return Err(HostFailure::FileBoundary);
    }
    for component in root.components().skip(1).chain(directory.components()) {
        let Component::Normal(name) = component else {
            return Err(HostFailure::FileBoundary);
        };
        parent = fs::openat(&parent, name, DIR, Mode::empty()).map_err(boundary)?;
    }

    #[cfg(target_os = "macos")]
    verify_location(&parent, root, protected, Some(basename))?;
    #[cfg(not(target_os = "macos"))]
    if crate::dlp::mentions_protected_data(&root.join(relative), protected) {
        return Err(HostFailure::FileBoundary);
    }

    match fs::statat(&parent, basename, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat)
            if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
                && stat.st_nlink == 1 => {}
        Err(Errno::NOENT) if write.is_some() => {}
        _ => return Err(HostFailure::FileBoundary),
    }

    if let Some(body) = write {
        if body.len() > HOST_BODY_LIMIT {
            return Err(HostFailure::Limit);
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| HostFailure::Failed)?;
        let temporary = format!(".exd-write-{}", hex::encode(random));
        let fd = fs::openat(
            &parent,
            temporary.as_str(),
            FILE | OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(boundary)?;
        let mut file = File::from(fd);
        let replace = || {
            if !context.is_current() {
                return Err(HostFailure::StaleContext);
            }
            #[cfg(target_os = "macos")]
            verify_location(&parent, root, protected, Some(basename))?;
            fs::renameat(&parent, temporary.as_str(), &parent, basename).map_err(boundary)
        };
        let result = file
            .write_all(body.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| HostFailure::Failed)
            .and_then(|()| replace());
        if result.is_err() {
            let _ = fs::unlinkat(&parent, temporary.as_str(), AtFlags::empty());
        }
        return result.map(|()| None);
    }

    let fd =
        fs::openat(&parent, basename, FILE | OFlags::RDONLY, Mode::empty()).map_err(boundary)?;
    #[cfg(target_os = "macos")]
    verify_location(&fd, root, protected, None)?;
    let stat = fs::fstat(&fd).map_err(boundary)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
        return Err(HostFailure::FileBoundary);
    }
    let mut contents = Vec::new();
    File::from(fd)
        .take((HOST_BODY_LIMIT + 1) as u64)
        .read_to_end(&mut contents)
        .map_err(|_| HostFailure::Failed)?;
    if contents.len() > HOST_BODY_LIMIT {
        return Err(HostFailure::Limit);
    }
    String::from_utf8(contents)
        .map(Some)
        .map_err(|_| HostFailure::Invalid)
}

#[cfg(not(unix))]
pub(super) fn access(
    _: &HostContext,
    _: &Path,
    _: &Path,
    _: &Path,
    _: Option<&str>,
) -> HostOutcome {
    Err(HostFailure::FileBoundary)
}

#[cfg(target_os = "macos")]
fn verify_location(
    descriptor: impl rustix::fd::AsFd,
    grant: &Path,
    protected: &Path,
    child: Option<&std::ffi::OsStr>,
) -> Result<(), HostFailure> {
    use std::os::unix::ffi::OsStrExt as _;
    let actual = rustix::fs::getpath(descriptor).map_err(|_| HostFailure::FileBoundary)?;
    let mut path = Path::new(std::ffi::OsStr::from_bytes(actual.to_bytes())).to_owned();
    if let Some(child) = child {
        path.push(child);
    }
    if !path.starts_with(grant) || crate::dlp::mentions_protected_data(&path, protected) {
        return Err(HostFailure::FileBoundary);
    }
    Ok(())
}
