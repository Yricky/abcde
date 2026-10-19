//! Session-owned, lazy HAP entry access. Archive names never become host paths.
use super::file::FileSource;
use super::temporary::EntryTemporary;
use abcde::{
    hap::{HapArchive, HapError},
    source::{ByteSource, ReadError, Source},
};
use std::{collections::HashMap, io::Write};
use tempfile::NamedTempFile;

struct OpenEntry {
    source: Source,
    // Deleted when the session closes, including when parsing/publication fails.
    _temporary: Option<NamedTempFile>,
}

/// All access stays on the owning worker thread, like core's `Source`.
/// Dropping the session removes its materialized entries; retained compressed
/// sources then fail their temporary file version check.
pub struct EntrySession {
    original: FileSource,
    archive: HapArchive,
    entries: HashMap<usize, OpenEntry>,
    temporary: Option<EntryTemporary>,
}
impl EntrySession {
    pub fn open(original: FileSource) -> Result<Self, HapError> {
        let archive = HapArchive::open(Source::new(original.clone()));
        original.validate()?;
        let archive = archive?;
        Ok(Self {
            original,
            archive,
            entries: HashMap::new(),
            temporary: None,
        })
    }

    pub fn archive(&self) -> &HapArchive {
        &self.archive
    }

    pub fn validate(&self) -> Result<(), ReadError> {
        self.original.validate()
    }

    /// Evict a cancelled operation's materialization. Later access verifies and
    /// materializes it again; archive names never influence the temporary path.
    pub fn discard_entry(&mut self, index: usize) -> bool {
        self.entries.remove(&index).is_some()
    }

    fn extract_verified(
        &self,
        index: usize,
        output: &mut impl Write,
        max_bytes: u64,
    ) -> Result<(), HapError> {
        let result = self.archive.extract_entry(index, output, max_bytes);
        // SourceCursor translates read errors to io::Error; restore the structured
        // source_changed result before returning or publishing extracted bytes.
        self.validate()?;
        result.map(|_| ())
    }

    /// Validates integrity before publication. Only the requested entry is read.
    /// `max_bytes` is an uncompressed-entry budget supplied by the caller.
    pub fn open_entry(&mut self, index: usize, max_bytes: u64) -> Result<Source, HapError> {
        self.validate()?;
        let entry = self
            .archive
            .entry(index)
            .ok_or(HapError::MissingEntry(index))?;
        if entry.size > max_bytes {
            return Err(HapError::Limit(format!(
                "entry {index} is {} bytes; limit {max_bytes}",
                entry.size
            )));
        }
        if let Some(open) = self.entries.get(&index) {
            // The temporary file is also checked when reopening an existing entry.
            open.source.read_exact_at(0, &mut [])?;
            self.validate()?;
            return Ok(open.source.clone());
        }
        let (source, temporary) = if entry.compression == 0 {
            // Core checks length, encryption, and CRC with a bounded streaming buffer.
            self.extract_verified(index, &mut std::io::sink(), max_bytes)?;
            (
                self.archive
                    .source()
                    .view(entry.data_range.offset, entry.size)?,
                None,
            )
        } else {
            if self.temporary.is_none() {
                self.temporary = Some(EntryTemporary::create()?);
            }
            let mut temporary = NamedTempFile::new_in(self.temporary.as_ref().unwrap().path())?;
            self.extract_verified(index, &mut temporary, max_bytes)?;
            temporary.flush()?;
            let source = Source::new(FileSource::open(temporary.path())?);
            (source, Some(temporary))
        };
        self.validate()?;
        let source = Source::new(VerifiedEntry {
            original: self.original.clone(),
            source,
        });
        self.entries.insert(
            index,
            OpenEntry {
                source: source.clone(),
                _temporary: temporary,
            },
        );
        Ok(source)
    }
}

struct VerifiedEntry {
    original: FileSource,
    source: Source,
}
impl ByteSource for VerifiedEntry {
    fn len(&self) -> u64 {
        self.source.len()
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        self.original.validate()?;
        let result = self.source.read_exact_at(offset, output);
        self.original.validate()?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tiny ZIP with a single stored or raw-DEFLATE entry. No host output names
    // are derived from this deliberately hostile archive path.
    fn fixture(compression: u16, corrupt_crc: bool) -> NamedTempFile {
        let name = b"../../outside.abc";
        let payload = b"hello";
        let crc = if corrupt_crc { 0u32 } else { 0x3610a686u32 };
        let packed = if compression == 8 {
            [b"\x01\x05\x00\xfa\xff".as_slice(), payload].concat()
        } else {
            payload.to_vec()
        };
        let mut local = vec![0; 30];
        local[0..4].copy_from_slice(&0x04034b50u32.to_le_bytes());
        local[4..6].copy_from_slice(&20u16.to_le_bytes());
        local[8..10].copy_from_slice(&compression.to_le_bytes());
        local[14..18].copy_from_slice(&crc.to_le_bytes());
        local[18..22].copy_from_slice(&(packed.len() as u32).to_le_bytes());
        local[22..26].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        local[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
        local.extend(name);
        local.extend(&packed);
        let mut central = vec![0; 46];
        central[0..4].copy_from_slice(&0x02014b50u32.to_le_bytes());
        central[4..6].copy_from_slice(&20u16.to_le_bytes());
        central[6..8].copy_from_slice(&20u16.to_le_bytes());
        central[10..12].copy_from_slice(&compression.to_le_bytes());
        central[16..20].copy_from_slice(&crc.to_le_bytes());
        central[20..24].copy_from_slice(&(packed.len() as u32).to_le_bytes());
        central[24..28].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        central[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend(name);
        let mut end = vec![0; 22];
        end[0..4].copy_from_slice(&0x06054b50u32.to_le_bytes());
        end[8..10].copy_from_slice(&1u16.to_le_bytes());
        end[10..12].copy_from_slice(&1u16.to_le_bytes());
        end[12..16].copy_from_slice(&(central.len() as u32).to_le_bytes());
        end[16..20].copy_from_slice(&(local.len() as u32).to_le_bytes());
        let mut temp = NamedTempFile::new().unwrap();
        temp.write_all(&local).unwrap();
        temp.write_all(&central).unwrap();
        temp.write_all(&end).unwrap();
        temp
    }

    #[test]
    fn stored_entry_is_verified_view_without_temporary_file() {
        let temp = fixture(0, false);
        let mut session = EntrySession::open(FileSource::open(temp.path()).unwrap()).unwrap();
        assert!(session.entries.is_empty());
        let source = session.open_entry(0, 5).unwrap();
        assert_eq!(source.read(1, 3).unwrap(), b"ell");
        assert!(session.entries[&0]._temporary.is_none());
        assert!(session.open_entry(0, 4).is_err());
        temp.as_file().set_len(0).unwrap();
        assert_eq!(source.read(1, 3), Err(ReadError::Changed));
        assert!(session.open_entry(0, 5).is_err());
    }

    #[test]
    fn compressed_entry_is_lazy_reused_and_deleted_with_session() {
        let temp = fixture(8, false);
        let mut session = EntrySession::open(FileSource::open(temp.path()).unwrap()).unwrap();
        assert!(session.entries.is_empty());
        assert!(session.open_entry(0, 4).is_err());
        assert!(session.entries.is_empty());
        let source = session.open_entry(0, 5).unwrap();
        let path = session.entries[&0]
            ._temporary
            .as_ref()
            .unwrap()
            .path()
            .to_owned();
        assert_eq!(source.read(0, 5).unwrap(), b"hello");
        assert_eq!(
            session.open_entry(0, 5).unwrap().read(0, 5).unwrap(),
            b"hello"
        );
        assert_eq!(session.entries.len(), 1);
        assert!(path.is_file());
        drop(session);
        assert!(!path.exists());
        assert_eq!(source.read(0, 5), Err(ReadError::Changed));
    }

    #[test]
    fn compressed_output_never_masks_original_change_or_crc_failure() {
        for compression in [0, 8] {
            let temp = fixture(compression, true);
            let mut session = EntrySession::open(FileSource::open(temp.path()).unwrap()).unwrap();
            assert!(session.open_entry(0, 5).is_err());
            assert!(session.entries.is_empty());
        }
        let temp = fixture(8, false);
        let mut session = EntrySession::open(FileSource::open(temp.path()).unwrap()).unwrap();
        let source = session.open_entry(0, 5).unwrap();
        assert_eq!(source.read(0, 5).unwrap(), b"hello");
        temp.as_file().set_len(0).unwrap();
        assert_eq!(source.read(0, 5), Err(ReadError::Changed));
        assert!(session.open_entry(0, 5).is_err());
    }
    #[test]
    fn source_change_during_extraction_is_structured_and_not_published() {
        struct MutatingWriter<'a>(&'a std::fs::File);
        impl Write for MutatingWriter<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.set_len(0)?;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let temp = fixture(8, false);
        let session = EntrySession::open(FileSource::open(temp.path()).unwrap()).unwrap();
        let result = session.extract_verified(0, &mut MutatingWriter(temp.as_file()), 5);
        assert!(matches!(result, Err(HapError::Source(ReadError::Changed))));
        assert!(session.entries.is_empty());
    }
    #[test]
    fn discarded_entry_is_deleted_and_can_be_materialized_again() {
        let temp = fixture(8, false);
        let mut session = EntrySession::open(FileSource::open(temp.path()).unwrap()).unwrap();
        let source = session.open_entry(0, 5).unwrap();
        let path = session.entries[&0]
            ._temporary
            .as_ref()
            .unwrap()
            .path()
            .to_owned();
        assert!(session.discard_entry(0));
        assert!(!path.exists());
        assert_eq!(source.read(0, 5), Err(ReadError::Changed));
        assert_eq!(
            session.open_entry(0, 5).unwrap().read(0, 5).unwrap(),
            b"hello"
        );
        assert!(!session.discard_entry(999));
    }
}
