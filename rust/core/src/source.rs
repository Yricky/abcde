//! Host-independent random access. No filesystem, runtime, or threading requirement.
use std::{
    fmt,
    io::{self, Read, Seek, SeekFrom},
    sync::Arc,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    Bounds {
        offset: u64,
        length: u64,
        available: u64,
    },
    Overflow,
    Changed,
    Io(String),
}
impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bounds {
                offset,
                length,
                available,
            } => write!(
                f,
                "read {offset:#x}+{length:#x} exceeds source length {available:#x}"
            ),
            Self::Overflow => write!(f, "source offset or allocation overflow"),
            Self::Changed => write!(f, "source_changed: reopen the original file"),
            Self::Io(message) => write!(f, "source read failed: {message}"),
        }
    }
}
impl std::error::Error for ReadError {}

// Keep the required adapter contract to exactly two methods.
#[allow(clippy::len_without_is_empty)]
pub trait ByteSource {
    fn len(&self) -> u64;
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError>;
}
pub fn check_range(total: u64, offset: u64, length: u64) -> Result<(), ReadError> {
    let end = offset.checked_add(length).ok_or(ReadError::Overflow)?;
    if end > total {
        return Err(ReadError::Bounds {
            offset,
            length,
            available: total,
        });
    }
    Ok(())
}
impl ByteSource for [u8] {
    fn len(&self) -> u64 {
        self.len() as u64
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        check_range(self.len() as u64, offset, output.len() as u64)?;
        let offset = usize::try_from(offset).map_err(|_| ReadError::Overflow)?;
        output.copy_from_slice(&self[offset..offset + output.len()]);
        Ok(())
    }
}
impl ByteSource for Vec<u8> {
    fn len(&self) -> u64 {
        self.len() as u64
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        self.as_slice().read_exact_at(offset, output)
    }
}
impl<const N: usize> ByteSource for [u8; N] {
    fn len(&self) -> u64 {
        N as u64
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        self.as_slice().read_exact_at(offset, output)
    }
}
impl<T: ByteSource + ?Sized> ByteSource for &T {
    fn len(&self) -> u64 {
        (**self).len()
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        (**self).read_exact_at(offset, output)
    }
}

/// Clone shares the source, never the bytes. Intentionally accepts non-Send sources.
#[derive(Clone)]
pub struct Source(Arc<dyn ByteSource>);
impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Source").field("len", &self.len()).finish()
    }
}
impl Source {
    pub fn new(source: impl ByteSource + 'static) -> Self {
        Self(Arc::new(source))
    }
    pub fn memory(bytes: Vec<u8>) -> Self {
        Self::new(bytes)
    }
    pub fn len(&self) -> u64 {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn read(&self, offset: u64, length: u64) -> Result<Vec<u8>, ReadError> {
        check_range(self.len(), offset, length)?;
        let length = usize::try_from(length).map_err(|_| ReadError::Overflow)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(length)
            .map_err(|_| ReadError::Overflow)?;
        output.resize(length, 0);
        self.read_exact_at(offset, &mut output)?;
        Ok(output)
    }
    pub fn view(&self, offset: u64, length: u64) -> Result<Self, ReadError> {
        check_range(self.len(), offset, length)?;
        Ok(Self::new(RangeSource {
            source: self.clone(),
            offset,
            length,
        }))
    }
    pub fn cursor(&self) -> SourceCursor {
        SourceCursor {
            source: self.clone(),
            pos: 0,
        }
    }
}
impl ByteSource for Source {
    fn len(&self) -> u64 {
        self.0.len()
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        check_range(self.len(), offset, output.len() as u64)?;
        self.0.read_exact_at(offset, output)
    }
}
struct RangeSource {
    source: Source,
    offset: u64,
    length: u64,
}
impl ByteSource for RangeSource {
    fn len(&self) -> u64 {
        self.length
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        check_range(self.length, offset, output.len() as u64)?;
        self.source.read_exact_at(
            self.offset.checked_add(offset).ok_or(ReadError::Overflow)?,
            output,
        )
    }
}
/// Adapts random access to libraries accepting standard Read/Seek. This performs no host I/O itself.
pub struct SourceCursor {
    source: Source,
    pos: u64,
}
impl Read for SourceCursor {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let n = output.len().min(
            self.source
                .len()
                .saturating_sub(self.pos)
                .min(usize::MAX as u64) as usize,
        );
        if n > 0 {
            self.source
                .read_exact_at(self.pos, &mut output[..n])
                .map_err(io::Error::other)?;
        }
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for SourceCursor {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.pos = match from {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(delta) => self
                .pos
                .checked_add_signed(delta)
                .ok_or_else(|| io::Error::other(ReadError::Overflow))?,
            SeekFrom::End(delta) => self
                .source
                .len()
                .checked_add_signed(delta)
                .ok_or_else(|| io::Error::other(ReadError::Overflow))?,
        };
        Ok(self.pos)
    }
}

/// Streaming digest shared by native and WASM callers.
pub fn digest(source: &dyn ByteSource) -> Result<String, ReadError> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut offset = 0;
    while offset < source.len() {
        let n = (source.len() - offset).min(buffer.as_slice().len() as u64) as usize;
        source.read_exact_at(offset, &mut buffer[..n])?;
        hash.update(&buffer[..n]);
        offset += n as u64;
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};
    struct Sparse {
        len: u64,
        reads: Rc<Cell<usize>>,
    }
    impl ByteSource for Sparse {
        fn len(&self) -> u64 {
            self.len
        }
        fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
            check_range(self.len, offset, output.len() as u64)?;
            self.reads.set(self.reads.get() + 1);
            output.fill((offset % 251) as u8);
            Ok(())
        }
    }
    #[test]
    fn sparse_u64_views_and_non_send_source() {
        let reads = Rc::new(Cell::new(0));
        let source = Source::new(Sparse {
            len: 1 << 40,
            reads: reads.clone(),
        });
        let view = source.view(1 << 35, 8).unwrap();
        assert_eq!(reads.get(), 0);
        assert_eq!(
            view.read(0, 4).unwrap(),
            vec![((1u64 << 35) % 251) as u8; 4]
        );
        assert_eq!(reads.get(), 1);
        assert!(view.read(7, 2).is_err());
        assert!(source.view(u64::MAX, 1).is_err());
        assert_eq!(reads.get(), 1);
    }
    #[test]
    fn seek_read_and_exact_ranges() {
        let source = Source::memory(vec![1, 2, 3, 4]);
        let mut cursor = source.view(1, 2).unwrap().cursor();
        cursor.seek(SeekFrom::End(-1)).unwrap();
        let mut bytes = Vec::new();
        cursor.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, [3]);
        assert!(cursor.seek(SeekFrom::Start(0)).is_ok());
        assert!(cursor.seek(SeekFrom::Current(-1)).is_err());
        assert!(source.read(4, 0).is_ok());
        assert!(source.read(5, 0).is_err());
    }
}
