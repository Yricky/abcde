//! Bounds-checked little-endian ABC reader.
use anyhow::{Context, Result, bail, ensure};

/// Each cursor buffers metadata reads; skipping payloads never reads their bytes.
pub(crate) struct Reader<'a> {
    source: &'a dyn crate::source::ByteSource,
    length: usize,
    buffer: Vec<u8>,
    buffer_start: usize,
    pub pos: usize,
}
impl<'a> Reader<'a> {
    pub fn new(source: &'a dyn crate::source::ByteSource, offset: usize) -> Result<Self> {
        let length = usize::try_from(source.len()).context("ABC size exceeds address space")?;
        ensure!(offset <= length, "offset {offset:#x} exceeds file size");
        Ok(Self {
            source,
            length,
            buffer: Vec::new(),
            buffer_start: offset,
            pos: offset,
        })
    }
    pub fn remaining(&self) -> usize {
        self.length - self.pos
    }
    pub fn skip(&mut self, len: usize) -> Result<()> {
        let end = self.pos.checked_add(len).context("offset overflow")?;
        ensure!(
            end <= self.length,
            "truncated ABC at {:#x}: need {len} bytes",
            self.pos
        );
        self.pos = end;
        Ok(())
    }
    pub fn take(&mut self, len: usize) -> Result<&[u8]> {
        let start = self.pos;
        let end = start.checked_add(len).context("offset overflow")?;
        ensure!(
            end <= self.length,
            "truncated ABC at {start:#x}: need {len} bytes"
        );
        if start < self.buffer_start || end > self.buffer_start + self.buffer.len() {
            let buffered = len.max(512).min(self.length - start);
            let mut buffer = vec![0; buffered];
            self.source
                .read_exact_at(start as u64, &mut buffer)
                .with_context(|| format!("ABC read at {start:#x}"))?;
            self.buffer = buffer;
            self.buffer_start = start;
        }
        self.pos = end;
        let offset = start - self.buffer_start;
        Ok(&self.buffer[offset..offset + len])
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    pub fn uleb(&mut self) -> Result<u32> {
        let start = self.pos;
        let mut value = 0u32;
        for shift in (0..35).step_by(7) {
            let b = self.u8()?;
            ensure!(
                shift != 28 || b & 0xf0 == 0,
                "ULEB128 overflow at {start:#x}"
            );
            value |= u32::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        bail!("unterminated ULEB128 at {start:#x}")
    }
    pub fn sleb(&mut self) -> Result<i32> {
        let mut value = 0u32;
        for index in 0..5 {
            let byte = self.u8()?;
            ensure!(
                index != 4 || matches!(byte, 0x00..=0x07 | 0x78..=0x7f),
                "signed field LEB128 overflow"
            );
            let shift = index * 7;
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                if byte & 0x40 != 0 && shift < 28 {
                    value |= u32::MAX << (shift + 7);
                }
                return Ok(value as i32);
            }
        }
        bail!("unterminated signed field LEB128")
    }
    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into()?))
    }
    pub fn count(&self, count: u32, min_size: usize, label: &str) -> Result<usize> {
        let count = count as usize;
        ensure!(
            count <= 1_000_000 && count <= self.remaining() / min_size,
            "invalid {label} count {count} at {:#x}",
            self.pos
        );
        Ok(count)
    }
    pub fn string(&mut self) -> Result<String> {
        let start = self.pos;
        let utf16_len = (self.uleb()? >> 1) as usize;
        ensure!(
            utf16_len <= self.remaining() && utf16_len <= 16 * 1024 * 1024,
            "invalid string length {utf16_len} at {start:#x}"
        );
        let mut units = Vec::with_capacity(utf16_len);
        for _ in 0..utf16_len {
            let first = self.u8()?;
            let unit = match first {
                1..=0x7f => u16::from(first),
                0xc0..=0xdf => {
                    let second = self.u8()?;
                    ensure!(
                        second & 0xc0 == 0x80,
                        "invalid MUTF-8 continuation at {start:#x}"
                    );
                    let unit = (u16::from(first & 0x1f) << 6) | u16::from(second & 0x3f);
                    ensure!(
                        unit >= 0x80 || (first == 0xc0 && second == 0x80),
                        "overlong MUTF-8 at {start:#x}"
                    );
                    unit
                }
                0xe0..=0xef => {
                    let second = self.u8()?;
                    let third = self.u8()?;
                    ensure!(
                        second & 0xc0 == 0x80 && third & 0xc0 == 0x80,
                        "invalid MUTF-8 continuation at {start:#x}"
                    );
                    let unit = (u16::from(first & 0x0f) << 12)
                        | (u16::from(second & 0x3f) << 6)
                        | u16::from(third & 0x3f);
                    ensure!(unit >= 0x800, "overlong MUTF-8 at {start:#x}");
                    unit
                }
                _ => bail!("invalid MUTF-8 leading byte {first:#x} at {start:#x}"),
            };
            units.push(unit);
        }
        ensure!(self.u8()? == 0, "missing MUTF-8 terminator at {start:#x}");
        String::from_utf16(&units).with_context(|| {
            format!(
                "unpaired UTF-16 surrogate at {start:#x} cannot be represented as a Rust string"
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_bytes_are_buffered_and_failed_reads_do_not_advance() {
        use crate::source::{ByteSource, ReadError};
        use std::cell::Cell;
        struct Counted {
            reads: Cell<usize>,
            fail: Cell<bool>,
        }
        impl ByteSource for Counted {
            fn len(&self) -> u64 {
                2048
            }
            fn read_exact_at(
                &self,
                _: u64,
                output: &mut [u8],
            ) -> std::result::Result<(), ReadError> {
                self.reads.set(self.reads.get() + 1);
                if self.fail.get() {
                    return Err(ReadError::Changed);
                }
                output.fill(7);
                Ok(())
            }
        }
        let source = Counted {
            reads: Cell::new(0),
            fail: Cell::new(false),
        };
        let mut reader = Reader::new(&source, 0).unwrap();
        for _ in 0..1024 {
            assert_eq!(reader.u8().unwrap(), 7);
        }
        assert_eq!(source.reads.get(), 2);
        source.fail.set(true);
        assert!(reader.u8().is_err());
        assert_eq!(reader.pos, 1024);
        source.fail.set(false);
        assert_eq!(reader.u8().unwrap(), 7);
        assert_eq!(reader.pos, 1025);
    }

    #[test]
    fn mutf8_null_and_surrogate_pair() {
        let bytes = [8, b'A', 0xc0, 0x80, 0xed, 0xa0, 0xbd, 0xed, 0xb8, 0x80, 0];
        assert_eq!(Reader::new(&bytes, 0).unwrap().string().unwrap(), "A\0😀");
    }
    #[test]
    fn rejects_truncated_and_overflowing_uleb() {
        for bytes in [&[0x80][..], &[0xff, 0xff, 0xff, 0xff, 0x10][..]] {
            assert!(Reader::new(&bytes, 0).unwrap().uleb().is_err());
        }
        assert_eq!(
            Reader::new(&[0xff, 0xff, 0xff, 0xff, 0x0f], 0)
                .unwrap()
                .uleb()
                .unwrap(),
            u32::MAX
        );
    }
    #[test]
    fn rejects_bad_strings() {
        for bytes in [
            &[2, b'a'][..],
            &[2, 0xc1, 0x80, 0][..],
            &[0xff, 0xff, 0xff, 0xff, 0x0f][..],
        ] {
            assert!(Reader::new(&bytes, 0).unwrap().string().is_err());
        }
    }
}
