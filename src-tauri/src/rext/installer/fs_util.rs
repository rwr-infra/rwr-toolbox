use std::collections::hash_map::RandomState;
use std::collections::BTreeMap;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::rext::manifest::{validate_relative_path, Sha256Hex};

use super::constants::SESSION_COUNTER;
use super::error::InstallerError;

// ---------------------------------------------------------------------------
// File system helpers
// ---------------------------------------------------------------------------

pub(super) fn io_error(context: impl Into<String>, error: io::Error) -> InstallerError {
    InstallerError::Io {
        context: context.into(),
        message: error.to_string(),
    }
}

pub(super) fn validate_target_path(path: &str) -> Result<(), InstallerError> {
    validate_relative_path(path).map_err(|reason| InstallerError::InvalidTargetPath {
        path: path.to_string(),
        reason,
    })
}

pub(super) fn file_type_is_link(file_type: &fs::FileType) -> bool {
    if file_type.is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if file_type.is_symlink_dir() || file_type.is_symlink_file() {
            return true;
        }
    }
    false
}

pub(super) fn metadata_is_link(metadata: &fs::Metadata) -> bool {
    file_type_is_link(&metadata.file_type())
}

/// Reject symlinks / junctions and non-directories on the existing part of a
/// game relative path. `expect_file` also rejects a directory at the final
/// component.
pub(super) fn ensure_ancestors_are_directories(
    game_dir: &Path,
    relative: &str,
    expect_file: bool,
) -> Result<(), InstallerError> {
    validate_target_path(relative)?;
    let components: Vec<&str> = relative.split('/').collect();
    let mut current = game_dir.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        current.push(component);
        let last = index + 1 == components.len();
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata_is_link(&metadata) {
                    return Err(InstallerError::SymlinkTarget {
                        path: current.display().to_string(),
                    });
                }
                if last {
                    if expect_file && metadata.is_dir() {
                        return Err(InstallerError::TargetConflict {
                            path: current.display().to_string(),
                            detail: "file expected but found a directory".to_string(),
                        });
                    }
                } else if !metadata.is_dir() {
                    return Err(InstallerError::TargetConflict {
                        path: current.display().to_string(),
                        detail: "path component is not a directory".to_string(),
                    });
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(io_error(format!("stat {}", current.display()), error)),
        }
    }
    Ok(())
}

/// Ensure a directory target is absent or a real directory; a file occupying
/// the directory name is a conflict, never a replaceable payload.
pub(super) fn ensure_directory_if_present(
    game_dir: &Path,
    relative: &str,
) -> Result<(), InstallerError> {
    ensure_ancestors_are_directories(game_dir, relative, false)?;
    let path = game_dir.join(relative);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(InstallerError::TargetConflict {
            path: path.display().to_string(),
            detail: "directory expected but found a file".to_string(),
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(format!("stat {}", path.display()), error)),
    }
}

pub(super) fn path_exists(path: &Path) -> Result<bool, InstallerError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(format!("stat {}", path.display()), error)),
    }
}

/// True when `path` equals `prefix` or lives below it. Both inputs are game
/// relative and already lowercased.
pub(super) fn path_is_within(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub(super) fn add_dir_chain(dirs: &mut BTreeMap<String, (usize, String)>, relative: &str) {
    let mut current = String::new();
    for (depth, component) in relative.split('/').enumerate() {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(component);
        dirs.entry(current.to_lowercase())
            .or_insert_with(|| (depth + 1, current.clone()));
    }
}

fn copy_path(source: &Path, destination: &Path) -> Result<(), InstallerError> {
    copy_path_io(source, destination)
        .map_err(|error| io_error(format!("backup {}", source.display()), error))
}

pub(super) fn copy_backup(
    backup_root: &Path,
    relative: &str,
    source: &Path,
) -> Result<(), InstallerError> {
    let destination = backup_root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
    copy_path(source, &destination)
}

pub(super) fn copy_path_io(source: &Path, destination: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if file_type_is_link(&metadata.file_type()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing to follow symbolic link {}", source.display()),
        ));
    }
    if metadata.is_dir() {
        fs::create_dir_all(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type_is_link(&file_type) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "refusing to follow symbolic link {}",
                        entry.path().display()
                    ),
                ));
            }
            copy_path_io(&entry.path(), &destination.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        copy_file_atomic(source, destination)
    }
}

/// Copy one file through a staged temporary file, `sync_all` and a
/// same-volume rename — the backup copies must be atomic like every other
/// write (spec §9.3 step 6).
fn copy_file_atomic(source: &Path, destination: &Path) -> io::Result<()> {
    let parent = destination.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no parent directory", destination.display()),
        )
    })?;
    fs::create_dir_all(parent)?;
    let file_name = destination.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no file name", destination.display()),
        )
    })?;
    let temp = parent.join(format!(
        ".{}.rext-copy-{}",
        file_name.to_string_lossy(),
        SESSION_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        // A manual stream copy keeps the temporary file writable on Windows
        // (`fs::copy` would carry over a read-only source attribute).
        let mut source_file = fs::File::open(source)?;
        let mut temp_file = fs::File::create(&temp)?;
        io::copy(&mut source_file, &mut temp_file)?;
        temp_file.sync_all()?;
        drop(temp_file);
        fs::rename(&temp, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Remove a file or directory, clearing read-only attributes first so a
/// rollback can restore a target that deliberately failed the commit.
pub(super) fn force_remove_path(path: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if file_type_is_link(&metadata.file_type()) {
        return fs::remove_file(path);
    }
    make_writable_recursive(path);
    if metadata.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn make_writable_recursive(path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if file_type_is_link(&metadata.file_type()) {
        return;
    }
    clear_readonly(path, &metadata);
    if metadata.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                make_writable_recursive(&entry.path());
            }
        }
    }
}

/// Clear the read-only bit so a rollback can restore a target that
/// deliberately failed the commit.
pub(super) fn clear_readonly(path: &Path, metadata: &fs::Metadata) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = metadata.permissions();
        let mode = permissions.mode();
        // Only add the owner write bit; `set_readonly(false)` would make the
        // file world writable on Unix.
        if mode & 0o200 == 0 {
            permissions.set_mode(mode | 0o200);
            let _ = fs::set_permissions(path, permissions);
        }
    }
    #[cfg(windows)]
    {
        // On Windows read-only is a file attribute, not a permission mode.
        #[allow(clippy::permissions_set_readonly_false)]
        {
            let mut permissions = metadata.permissions();
            if permissions.readonly() {
                permissions.set_readonly(false);
                let _ = fs::set_permissions(path, permissions);
            }
        }
    }
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), InstallerError> {
    let parent = path.parent().ok_or_else(|| InstallerError::Io {
        context: format!("resolve parent of {}", path.display()),
        message: "path has no parent directory".to_string(),
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| InstallerError::Io {
            context: format!("resolve file name of {}", path.display()),
            message: "file name is missing or not valid UTF-8".to_string(),
        })?;
    let counter = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".{file_name}.tmp-{}-{counter}", std::process::id()));
    let write_result = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp);
        return Err(io_error(format!("write {}", temp.display()), error));
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(io_error(format!("replace {}", path.display()), error));
    }
    Ok(())
}

pub(super) fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

pub(super) fn hash_file(path: &Path) -> io::Result<Sha256Hex> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(Sha256Hex::from_bytes(hasher.finalize().into()))
}

pub(super) fn new_txid() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(nanos);
    hasher.write_u64(counter);
    format!("{nanos:x}-{:016x}", hasher.finish())
}
