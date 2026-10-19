//! Owned entry-cache directories. Locked live sessions are never reclaimed.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tempfile::TempDir;
const MARKER: &[u8] = b"ABCDecoder temporary entry cache v1\n";

pub struct EntryTemporary {
    directory: TempDir,
    // Keep the lock until after ordinary TempDir cleanup.
    _lease: File,
}
impl EntryTemporary {
    pub fn create() -> std::io::Result<Self> {
        Self::create_in(&std::env::temp_dir().join("abcdecoder-entry-cache"))
    }
    fn create_in(root: &Path) -> std::io::Result<Self> {
        match fs::symlink_metadata(root) {
            Ok(meta) if !meta.file_type().is_dir() => {
                return Err(std::io::Error::other("entry cache root is not a directory"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                match builder.create(root) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
                if !fs::symlink_metadata(root)?.file_type().is_dir() {
                    return Err(std::io::Error::other("entry cache root is not a directory"));
                }
            }
            Err(error) => return Err(error),
        }
        reclaim(root)?;
        let directory = tempfile::Builder::new()
            .prefix("session-")
            .tempdir_in(root)?;
        let mut lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(directory.path().join(".owner"))?;
        lease.lock()?;
        lease.write_all(MARKER)?;
        lease.flush()?;
        Ok(Self {
            directory,
            _lease: lease,
        })
    }
    pub fn path(&self) -> &Path {
        self.directory.path()
    }
}
fn reclaim(root: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with("session-")
            || !entry.file_type()?.is_dir()
        {
            continue;
        }
        let path: PathBuf = entry.path().join(".owner");
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
            continue;
        }
        let Ok(mut lease) = OpenOptions::new().read(true).write(true).open(&path) else {
            continue;
        };
        if lease.try_lock().is_err() {
            continue;
        }
        let mut marker = Vec::new();
        (&mut lease)
            .take(MARKER.len() as u64 + 1)
            .read_to_end(&mut marker)?;
        if marker == MARKER {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_sessions_are_kept_and_abandoned_owned_directories_reclaimed() {
        let root = tempfile::tempdir().unwrap();
        let live = EntryTemporary::create_in(root.path()).unwrap();
        let live_path = live.path().to_owned();
        let stale = root.path().join("session-stale");
        fs::create_dir(&stale).unwrap();
        fs::write(stale.join(".owner"), MARKER).unwrap();
        fs::write(stale.join("entry"), b"payload").unwrap();
        let unrelated = root.path().join("session-unrelated");
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join(".owner"), b"other application").unwrap();
        let other = EntryTemporary::create_in(root.path()).unwrap();
        assert!(live_path.is_dir());
        assert!(!stale.exists());
        assert!(unrelated.is_dir());
        drop(other);
        drop(live);
        assert!(!live_path.exists());
    }
    #[cfg(unix)]
    #[test]
    fn linked_cache_roots_and_sessions_are_not_followed() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join(".owner"), MARKER).unwrap();
        symlink(outside.path(), root.path().join("session-link")).unwrap();
        let live = EntryTemporary::create_in(root.path()).unwrap();
        assert!(outside.path().join(".owner").exists());
        assert!(EntryTemporary::create_in(&root.path().join("session-link")).is_err());
        drop(live);
    }
}
