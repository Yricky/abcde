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
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        if entry.file_name().to_string_lossy().starts_with("session-") {
            reclaim_candidate(&entry.path());
        }
    }
    Ok(())
}

fn reclaim_candidate(dir_path: &Path) {
    // Best-effort per candidate: concurrent create/drop/reclaim may remove or
    // replace entries at any point, so NotFound and other IO errors skip only.
    let Ok(entry_meta) = fs::symlink_metadata(dir_path) else {
        return;
    };
    if !entry_meta.is_dir() || entry_meta.file_type().is_symlink() {
        return;
    }
    let owner_path: PathBuf = dir_path.join(".owner");
    if !fs::symlink_metadata(&owner_path)
        .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink())
    {
        return;
    }
    let Ok(mut lease) = OpenOptions::new().read(true).write(true).open(&owner_path) else {
        return;
    };
    if lease.try_lock().is_err() {
        return;
    }
    let mut marker = Vec::new();
    if (&mut lease)
        .take(MARKER.len() as u64 + 1)
        .read_to_end(&mut marker)
        .is_err()
        || marker != MARKER
    {
        return;
    }

    // try_lock on an already-open fd can succeed on an inode that another
    // reclaimer just unlinked. Only remove when the named .owner and directory
    // are still the exact files we locked and inspected.
    let Ok(owner_meta) = fs::symlink_metadata(&owner_path) else {
        return;
    };
    if !owner_meta.is_file() || owner_meta.file_type().is_symlink() {
        return;
    }
    let Ok(lease_meta) = lease.metadata() else {
        return;
    };
    if !same_file(&owner_meta, &lease_meta) {
        return;
    }
    let Ok(current_dir_meta) = fs::symlink_metadata(dir_path) else {
        return;
    };
    if !current_dir_meta.is_dir()
        || current_dir_meta.file_type().is_symlink()
        || !same_file(&entry_meta, &current_dir_meta)
    {
        return;
    }
    // NotFound and DirectoryNotEmpty (and any other per-entry failure) are
    // best-effort and must never fail a live create().
    let _ = fs::remove_dir_all(dir_path);
}

#[cfg(unix)]
fn same_file(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    left.dev() == right.dev() && left.ino() == right.ino()
}

#[cfg(not(unix))]
fn same_file(_left: &fs::Metadata, _right: &fs::Metadata) -> bool {
    // Non-Unix fallback relies on the existence/is_file/is_dir checks above.
    true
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

    #[test]
    fn concurrent_create_and_reclaim_stress_keeps_live_entries() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..16 {
            let stale = root.path().join(format!("session-seed-stale-{index}"));
            fs::create_dir(&stale).unwrap();
            fs::write(stale.join(".owner"), MARKER).unwrap();
        }
        let mut handles = Vec::new();
        for thread_index in 0..8 {
            let root_path = root.path().to_owned();
            handles.push(std::thread::spawn(move || -> std::io::Result<()> {
                for iteration in 0..100 {
                    let entry = EntryTemporary::create_in(&root_path)?;
                    let payload_path = entry.path().join("payload");
                    let payload = format!("thread-{thread_index}-iter-{iteration}");
                    fs::write(&payload_path, payload.as_bytes())?;
                    for _ in 0..4 {
                        std::thread::yield_now();
                        assert!(entry.path().is_dir(), "live session directory vanished");
                        assert_eq!(fs::read(&payload_path)?, payload.as_bytes());
                    }
                    let path = entry.path().to_owned();
                    drop(entry);
                    assert!(!path.exists());
                    std::thread::yield_now();
                }
                Ok(())
            }));
        }
        for handle in handles {
            handle
                .join()
                .expect("stress worker panicked")
                .expect("create_in failed under concurrency");
        }
    }

    #[test]
    fn stale_marker_directory_removed_cleanly_and_non_matching_kept() {
        let root = tempfile::tempdir().unwrap();
        let stale = root.path().join("session-stale");
        fs::create_dir_all(stale.join("nested")).unwrap();
        fs::write(stale.join(".owner"), MARKER).unwrap();
        fs::write(stale.join("nested/payload"), b"stale").unwrap();

        for (name, owner) in [
            ("session-other", &b"other application"[..]),
            ("session-partial-marker", &MARKER[..MARKER.len() - 1]),
            ("session-empty-owner", &b""[..]),
            (
                "session-extra-byte",
                b"ABCDecoder temporary entry cache v1\nx",
            ),
        ] {
            let dir = root.path().join(name);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join(".owner"), owner).unwrap();
        }
        let non_session = root.path().join("keep-dir");
        fs::create_dir(&non_session).unwrap();
        fs::write(non_session.join(".owner"), MARKER).unwrap();
        let plain_file = root.path().join("session-plain-file");
        fs::write(&plain_file, MARKER).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&non_session, root.path().join("session-symlink")).unwrap();
        }

        reclaim(root.path()).unwrap();

        assert!(!stale.exists());
        for name in [
            "session-other",
            "session-partial-marker",
            "session-empty-owner",
            "session-extra-byte",
            "keep-dir",
            "session-plain-file",
        ] {
            assert!(root.path().join(name).exists(), "{name} should be kept");
        }
        #[cfg(unix)]
        assert!(root.path().join("session-symlink").exists());
    }

    #[test]
    fn live_locked_session_with_marker_survives_other_thread_reclaim() {
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().to_owned();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let live = EntryTemporary::create_in(&root_path).unwrap();
            ready_tx.send(live.path().to_owned()).unwrap();
            release_rx.recv().unwrap();
            drop(live);
        });

        let live_path = ready_rx.recv().unwrap();
        assert_eq!(fs::read(live_path.join(".owner")).unwrap(), MARKER);

        reclaim(root.path()).unwrap();
        assert!(live_path.is_dir());
        assert_eq!(fs::read(live_path.join(".owner")).unwrap(), MARKER);

        let second = EntryTemporary::create_in(root.path()).unwrap();
        assert_ne!(second.path(), live_path);
        assert!(live_path.is_dir());
        let second_path = second.path().to_owned();
        drop(second);
        assert!(!second_path.exists());
        assert!(live_path.is_dir());

        release_tx.send(()).unwrap();
        worker.join().unwrap();
        assert!(!live_path.exists());
        reclaim(root.path()).unwrap();
    }

    #[test]
    fn reclaim_candidate_handles_unlinked_and_recreated_paths() {
        let root = tempfile::tempdir().unwrap();
        let dir_path = root.path().join("session-recycled");
        fs::create_dir(&dir_path).unwrap();
        fs::write(dir_path.join(".owner"), MARKER).unwrap();

        // Pre-open .owner, then unlink the directory underneath that handle and
        // recreate a different (now live) session directory at the same path.
        let mut stale_fd = OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir_path.join(".owner"))
            .unwrap();
        fs::remove_dir_all(&dir_path).unwrap();

        let live_lease_path = dir_path.join(".owner");
        fs::create_dir(&dir_path).unwrap();
        let mut live_lease = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&live_lease_path)
            .unwrap();
        live_lease.lock().unwrap();
        live_lease.write_all(MARKER).unwrap();
        live_lease.flush().unwrap();
        fs::write(dir_path.join("payload"), b"live payload").unwrap();

        // Prove the premise: locking and reading the stale unlinked fd succeeds,
        // yet it refers to a different inode than the named .owner on disk.
        stale_fd.try_lock().unwrap();
        let mut stale_marker = Vec::new();
        stale_fd.read_to_end(&mut stale_marker).unwrap();
        assert_eq!(stale_marker, MARKER);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_ne!(
                stale_fd.metadata().unwrap().ino(),
                fs::symlink_metadata(&live_lease_path).unwrap().ino()
            );
        }
        drop(stale_fd);

        reclaim_candidate(&dir_path);
        reclaim(root.path()).unwrap();
        assert!(dir_path.is_dir());
        assert_eq!(fs::read(&live_lease_path).unwrap(), MARKER);
        assert_eq!(fs::read(dir_path.join("payload")).unwrap(), b"live payload");

        // Disappearing candidates and a concurrently removed root are non-fatal.
        reclaim_candidate(&root.path().join("session-missing"));
        let gone_root = root.path().join("gone-root");
        fs::create_dir(&gone_root).unwrap();
        fs::remove_dir(&gone_root).unwrap();
        reclaim(&gone_root).unwrap();
    }
}
