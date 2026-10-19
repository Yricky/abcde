use abcde::source::{ByteSource, ReadError, check_range};
use std::{
    collections::VecDeque,
    fs::{File, Metadata},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::SystemTime,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Version {
    length: u64,
    modified: SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
}
impl Version {
    fn read(meta: &Metadata) -> Result<Self, ReadError> {
        if !meta.is_file() {
            return Err(ReadError::Io("input is not a regular file".into()));
        }
        Ok(Self {
            length: meta.len(),
            modified: meta.modified().map_err(io_error)?,
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (meta.dev(), meta.ino())
            },
        })
    }
}
fn io_error(error: std::io::Error) -> ReadError {
    ReadError::Io(error.to_string())
}
#[derive(Default)]
pub struct ReadStats {
    /// Successful physical read syscalls (cache fills), excluding cache hits.
    pub calls: AtomicU64,
    /// Bytes physically read from the file, including bounded read-ahead.
    pub bytes: AtomicU64,
    pub logical_calls: AtomicU64,
    pub logical_bytes: AtomicU64,
    /// Pages served from the cache (a logical read may span multiple pages).
    pub cache_hits: AtomicU64,
    /// Allocated cache payload capacity; excludes fixed bookkeeping and callers.
    pub cached_bytes: AtomicU64,
}
/// Payload capacity per opened file. Pages are allocated only on a cache miss.
pub const CACHE_PAGE_BYTES: usize = 4 * 1024;
pub const CACHE_PAGES: usize = 256;
pub const CACHE_CAPACITY_BYTES: usize = CACHE_PAGE_BYTES * CACHE_PAGES;
#[derive(Default)]
struct Cache {
    pages: VecDeque<(u64, Vec<u8>)>,
}
/// Opened file identity with a bounded LRU read cache. Clones share all state.
/// Every read, including a cache hit, checks both the handle and path.
#[derive(Clone)]
pub struct FileSource {
    file: Arc<File>,
    path: PathBuf,
    version: Version,
    invalid: Arc<AtomicBool>,
    cache: Arc<Mutex<Cache>>,
    pub stats: Arc<ReadStats>,
}
impl FileSource {
    pub fn open(path: &Path) -> Result<Self, ReadError> {
        let path = std::fs::canonicalize(path).map_err(io_error)?;
        let file = File::open(&path).map_err(io_error)?;
        let version = Version::read(&file.metadata().map_err(io_error)?)?;
        let result = Self {
            file: Arc::new(file),
            path,
            version,
            invalid: Arc::new(AtomicBool::new(false)),
            cache: Arc::default(),
            stats: Arc::default(),
        };
        result.validate()?;
        Ok(result)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn validate(&self) -> Result<(), ReadError> {
        let matches = || -> Result<bool, ReadError> {
            Ok(
                Version::read(&self.file.metadata().map_err(io_error)?)? == self.version
                    && Version::read(&std::fs::metadata(&self.path).map_err(io_error)?)?
                        == self.version,
            )
        };
        if self.invalid.load(Ordering::Relaxed) || !matches().unwrap_or(false) {
            self.invalid.store(true, Ordering::Relaxed);
            return Err(ReadError::Changed);
        }
        Ok(())
    }
}
impl ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.version.length
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        self.validate()?;
        check_range(self.len(), offset, output.len() as u64)?;
        self.stats.logical_calls.fetch_add(1, Ordering::Relaxed);
        self.stats
            .logical_bytes
            .fetch_add(output.len() as u64, Ordering::Relaxed);
        let result = self.read_cached(offset, output);
        // Even a failed physical read must report a concurrent source change.
        self.validate()?;
        result
    }
}
impl FileSource {
    fn read_cached(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| ReadError::Io("file cache lock poisoned".into()))?;
        let mut done = 0;
        while done < output.len() {
            let at = offset + done as u64;
            let page_offset = at / CACHE_PAGE_BYTES as u64 * CACHE_PAGE_BYTES as u64;
            let page = if let Some(index) = cache
                .pages
                .iter()
                .position(|(offset, _)| *offset == page_offset)
            {
                self.stats.cache_hits.fetch_add(1, Ordering::Relaxed);
                cache.pages.remove(index).unwrap()
            } else {
                // Evict before allocating, so even the fill never exceeds the payload budget.
                let mut bytes = if cache.pages.len() == CACHE_PAGES {
                    cache.pages.pop_back().unwrap().1
                } else {
                    Vec::with_capacity(CACHE_PAGE_BYTES)
                };
                bytes.resize(
                    (self.len() - page_offset).min(CACHE_PAGE_BYTES as u64) as usize,
                    0,
                );
                if let Err(error) = self.read_physical(page_offset, &mut bytes) {
                    self.stats.cached_bytes.store(
                        (cache.pages.len() * CACHE_PAGE_BYTES) as u64,
                        Ordering::Relaxed,
                    );
                    return Err(error);
                }
                (page_offset, bytes)
            };
            let within = (at - page_offset) as usize;
            let n = (page.1.len() - within).min(output.len() - done);
            output[done..done + n].copy_from_slice(&page.1[within..within + n]);
            cache.pages.push_front(page);
            self.stats.cached_bytes.store(
                (cache.pages.len() * CACHE_PAGE_BYTES) as u64,
                Ordering::Relaxed,
            );
            done += n;
        }
        Ok(())
    }
    fn read_physical(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        let mut done = 0;
        while done < output.len() {
            #[cfg(unix)]
            let read = {
                use std::os::unix::fs::FileExt;
                self.file.read_at(&mut output[done..], offset + done as u64)
            };
            #[cfg(windows)]
            let read = {
                use std::os::windows::fs::FileExt;
                self.file
                    .seek_read(&mut output[done..], offset + done as u64)
            };
            #[cfg(not(any(unix, windows)))]
            let read = {
                use std::io::{Read, Seek};
                let mut file = self.file.try_clone().map_err(io_error)?;
                file.seek(std::io::SeekFrom::Start(offset + done as u64))
                    .map_err(io_error)?;
                file.read(&mut output[done..])
            };
            match read {
                Ok(0) => {
                    self.invalid.store(true, Ordering::Relaxed);
                    return Err(ReadError::Changed);
                }
                Ok(n) => {
                    self.stats.calls.fetch_add(1, Ordering::Relaxed);
                    self.stats.bytes.fetch_add(n as u64, Ordering::Relaxed);
                    done += n;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(io_error(e)),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn exact_reads_detect_replacement_and_truncation() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        temp.write_all(b"abcdefgh").unwrap();
        let source = FileSource::open(temp.path()).unwrap();
        let mut data = [0; 3];
        source.read_exact_at(2, &mut data).unwrap();
        assert_eq!(&data, b"cde");
        assert!(source.read_exact_at(7, &mut data).is_err());
        temp.as_file().set_len(3).unwrap();
        assert_eq!(source.read_exact_at(0, &mut data), Err(ReadError::Changed));
        temp.as_file().set_len(8).unwrap();
        assert_eq!(source.validate(), Err(ReadError::Changed));
        let source = FileSource::open(temp.path()).unwrap();
        let mut other = tempfile::NamedTempFile::new_in(temp.path().parent().unwrap()).unwrap();
        other.write_all(b"12345678").unwrap();
        source.read_exact_at(0, &mut data).unwrap();
        #[cfg(unix)]
        other
            .as_file()
            .set_modified(source.version.modified)
            .unwrap();
        other.persist(temp.path()).unwrap();
        assert_eq!(source.read_exact_at(0, &mut data), Err(ReadError::Changed));
        assert_eq!(source.validate(), Err(ReadError::Changed));
    }
    #[test]
    fn cache_is_lazy_bounded_and_reads_across_page_boundaries() {
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        let data: Vec<u8> = (0..CACHE_CAPACITY_BYTES * 3)
            .map(|i| (i % 251) as u8)
            .collect();
        temp.write_all(&data).unwrap();
        let source = FileSource::open(temp.path()).unwrap();
        assert_eq!(source.stats.calls.load(Ordering::Relaxed), 0);
        assert_eq!(source.stats.cached_bytes.load(Ordering::Relaxed), 0);
        let mut output = [0; 100];
        source
            .read_exact_at((CACHE_PAGE_BYTES - 50) as u64, &mut output)
            .unwrap();
        assert_eq!(&output, &data[CACHE_PAGE_BYTES - 50..CACHE_PAGE_BYTES + 50]);
        assert_eq!(source.stats.calls.load(Ordering::Relaxed), 2);
        source
            .read_exact_at((CACHE_PAGE_BYTES - 50) as u64, &mut output)
            .unwrap();
        assert_eq!(source.stats.calls.load(Ordering::Relaxed), 2);
        assert_eq!(source.stats.logical_calls.load(Ordering::Relaxed), 2);
        for i in 0..CACHE_PAGES * 3 {
            source
                .read_exact_at((i * CACHE_PAGE_BYTES) as u64, &mut output)
                .unwrap();
            assert_eq!(
                &output,
                &data[i * CACHE_PAGE_BYTES..i * CACHE_PAGE_BYTES + 100]
            );
            assert!(
                source.stats.cached_bytes.load(Ordering::Relaxed) <= CACHE_CAPACITY_BYTES as u64
            );
        }
        let calls = source.stats.calls.load(Ordering::Relaxed);
        source.read_exact_at(0, &mut output).unwrap();
        assert_eq!(source.stats.calls.load(Ordering::Relaxed), calls + 1);
        let mut all = vec![0; data.len()];
        source.read_exact_at(0, &mut all).unwrap();
        assert_eq!(all, data);
        assert_eq!(
            source.stats.cached_bytes.load(Ordering::Relaxed),
            CACHE_CAPACITY_BYTES as u64
        );
        assert!(source.read_exact_at(source.len(), &mut []).is_ok());
        assert!(source.read_exact_at(source.len() + 1, &mut []).is_err());
        assert!(source.read_exact_at(u64::MAX, &mut output).is_err());
    }

    #[test]
    fn cached_same_length_modification_is_sticky_across_clones() {
        use std::{
            io::{Seek, SeekFrom},
            time::Duration,
        };
        let mut temp = tempfile::NamedTempFile::new().unwrap();
        temp.write_all(b"abcdefgh").unwrap();
        let source = FileSource::open(temp.path()).unwrap();
        let clone = source.clone();
        let mut output = [0; 3];
        source.read_exact_at(0, &mut output).unwrap();
        temp.seek(SeekFrom::Start(0)).unwrap();
        temp.write_all(b"xyz").unwrap();
        temp.as_file()
            .set_modified(source.version.modified + Duration::from_secs(1))
            .unwrap();
        assert_eq!(clone.read_exact_at(0, &mut output), Err(ReadError::Changed));
        // Restoring observable metadata cannot revive an invalidated session.
        temp.as_file()
            .set_modified(source.version.modified)
            .unwrap();
        assert_eq!(
            source.read_exact_at(0, &mut output),
            Err(ReadError::Changed)
        );
        assert_eq!(source.stats.calls.load(Ordering::Relaxed), 1);
    }
}
