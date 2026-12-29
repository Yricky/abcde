//! Random-access HAP/ZIP browsing and streamed extraction. No filesystem or OS crypto.
mod ber;
mod config;
mod sign;
mod verify;
use crate::source::{ReadError, Source, check_range};
pub use config::*;
use serde::Serialize;
pub use sign::*;
use std::{
    fmt,
    io::{Read, Write},
};
pub use verify::*;

pub const ENTRY_RES_INDEX: &str = "resources.index";
pub const ENTRY_MODULE_JSON: &str = "module.json";
pub const ENTRY_PACK_INFO: &str = "pack.info";
pub const DIR_ETS: &str = "ets";
pub const DIR_LIB: &str = "libs";
pub const DIR_RES: &str = "resources";
pub const MAX_METADATA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: u64 = 1_000_000;

#[derive(Debug)]
pub enum HapError {
    Source(ReadError),
    Invalid(String),
    Unsupported(String),
    Limit(String),
    MissingEntry(usize),
    Config(String),
    Cms(String),
    Io(std::io::Error),
}
impl fmt::Display for HapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(e) => write!(f, "{e}"),
            Self::Invalid(e) => write!(f, "invalid HAP: {e}"),
            Self::Unsupported(e) => write!(f, "unsupported HAP: {e}"),
            Self::Limit(e) => write!(f, "HAP limit exceeded: {e}"),
            Self::MissingEntry(i) => write!(f, "HAP entry index {i} does not exist"),
            Self::Config(e) => write!(f, "HAP configuration: {e}"),
            Self::Cms(e) => write!(f, "HAP CMS: {e}"),
            Self::Io(e) => write!(f, "HAP stream: {e}"),
        }
    }
}
impl std::error::Error for HapError {}
impl From<ReadError> for HapError {
    fn from(e: ReadError) -> Self {
        Self::Source(e)
    }
}
impl From<std::io::Error> for HapError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
fn invalid(message: impl Into<String>) -> HapError {
    HapError::Invalid(message.into())
}
fn u16le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}
fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64le(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct ByteRange {
    pub offset: u64,
    pub length: u64,
}
impl ByteRange {
    pub fn end(self) -> Result<u64, HapError> {
        self.offset
            .checked_add(self.length)
            .ok_or_else(|| invalid("range overflow"))
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct EndOfCentralDirectory {
    pub range: ByteRange,
    pub disk_number: u16,
    pub central_directory_disk: u16,
    pub entries_on_disk: u64,
    pub entry_count: u64,
    pub central_directory: ByteRange,
    pub comment: Vec<u8>,
    pub zip64: bool,
}
impl EndOfCentralDirectory {
    pub fn parse(source: &Source) -> Result<Self, HapError> {
        if source.len() < 22 {
            return Err(invalid("EOCD requires at least 22 bytes"));
        }
        let tail_offset = source.len().saturating_sub(22 + 65535);
        let tail = source.read(tail_offset, source.len() - tail_offset)?;
        let pos = (0..=tail.len() - 22)
            .rev()
            .find(|&i| {
                tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]
                    && i + 22 + u16le(&tail, i + 20) as usize == tail.len()
            })
            .ok_or_else(|| {
                invalid("EOCD signature or comment length does not match archive end")
            })?;
        let e = &tail[pos..];
        let mut out = Self {
            range: ByteRange {
                offset: tail_offset + pos as u64,
                length: e.len() as u64,
            },
            disk_number: u16le(e, 4),
            central_directory_disk: u16le(e, 6),
            entries_on_disk: u16le(e, 8) as u64,
            entry_count: u16le(e, 10) as u64,
            central_directory: ByteRange {
                offset: u32le(e, 16) as u64,
                length: u32le(e, 12) as u64,
            },
            comment: e[22..].to_vec(),
            zip64: false,
        };
        let mut directory_end_limit = out.range.offset;
        if out.entry_count == u16::MAX as u64
            || out.entries_on_disk == u16::MAX as u64
            || out.central_directory.offset == u32::MAX as u64
            || out.central_directory.length == u32::MAX as u64
        {
            let locator_offset = out
                .range
                .offset
                .checked_sub(20)
                .ok_or_else(|| invalid("missing ZIP64 locator"))?;
            let locator = source.read(locator_offset, 20)?;
            if u32le(&locator, 0) != 0x07064b50 {
                return Err(invalid("missing ZIP64 locator signature"));
            }
            if u32le(&locator, 4) != 0 || u32le(&locator, 16) != 1 {
                return Err(HapError::Unsupported("multi-disk ZIP64 archive".into()));
            }
            let zip64_offset = u64le(&locator, 8);
            let z = source.read(zip64_offset, 56)?;
            if u32le(&z, 0) != 0x06064b50 || u64le(&z, 4) < 44 {
                return Err(invalid("invalid ZIP64 EOCD"));
            }
            check_range(
                locator_offset,
                zip64_offset,
                u64le(&z, 4)
                    .checked_add(12)
                    .ok_or_else(|| invalid("ZIP64 length overflow"))?,
            )?;
            if u32le(&z, 16) != 0 || u32le(&z, 20) != 0 {
                return Err(HapError::Unsupported("multi-disk ZIP64 archive".into()));
            }
            out.entries_on_disk = u64le(&z, 24);
            out.entry_count = u64le(&z, 32);
            out.central_directory = ByteRange {
                offset: u64le(&z, 48),
                length: u64le(&z, 40),
            };
            out.zip64 = true;
            directory_end_limit = zip64_offset;
        }
        if out.disk_number != 0
            || out.central_directory_disk != 0
            || out.entries_on_disk != out.entry_count
        {
            return Err(HapError::Unsupported("multi-disk ZIP archive".into()));
        }
        check_range(
            directory_end_limit,
            out.central_directory.offset,
            out.central_directory.length,
        )?;
        if out.entry_count > MAX_ENTRIES || out.central_directory.length > MAX_METADATA_BYTES {
            return Err(HapError::Limit(
                "central directory exceeds 1,000,000 entries or 64 MiB".into(),
            ));
        }
        Ok(out)
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct HapEntry {
    pub index: usize,
    pub name: String,
    pub raw_name: Vec<u8>,
    pub size: u64,
    pub compressed_size: u64,
    pub compression: u16,
    pub crc32: u32,
    pub flags: u16,
    pub is_directory: bool,
    pub local_header_offset: u64,
    pub central_directory_range: ByteRange,
    pub data_range: ByteRange,
    pub comment: Vec<u8>,
}
#[derive(Debug, Clone)]
pub struct HapArchive {
    source: Source,
    eocd: EndOfCentralDirectory,
    entries: Vec<HapEntry>,
}
impl HapArchive {
    pub fn open(source: Source) -> Result<Self, HapError> {
        let eocd = EndOfCentralDirectory::parse(&source)?;
        let mut entries = Vec::new();
        let mut at = eocd.central_directory.offset;
        let end = eocd.central_directory.end()?;
        for index in 0..eocd.entry_count as usize {
            check_range(end, at, 46)?;
            let h = source.read(at, 46)?;
            if u32le(&h, 0) != 0x02014b50 {
                return Err(invalid(format!(
                    "central directory entry {index} signature at {at:#x}"
                )));
            }
            let name_len = u16le(&h, 28) as u64;
            let extra_len = u16le(&h, 30) as u64;
            let comment_len = u16le(&h, 32) as u64;
            let length = 46 + name_len + extra_len + comment_len;
            check_range(end, at, length)?;
            let tail = source.read(at + 46, length - 46)?;
            let raw_name = tail[..name_len as usize].to_vec();
            let flags = u16le(&h, 8);
            let name = if flags & 0x800 != 0 {
                String::from_utf8(raw_name.clone())
                    .map_err(|_| invalid(format!("entry {index} UTF-8 path")))?
            } else {
                decode_cp437(&raw_name)
            };
            let extra = &tail[name_len as usize..(name_len + extra_len) as usize];
            let mut size = u32le(&h, 24) as u64;
            let mut compressed_size = u32le(&h, 20) as u64;
            let mut local_header_offset = u32le(&h, 42) as u64;
            let mut disk = u16le(&h, 34) as u32;
            let needs_zip64 = size == u32::MAX as u64
                || compressed_size == u32::MAX as u64
                || local_header_offset == u32::MAX as u64
                || disk == u16::MAX as u32;
            let mut extra_at = 0;
            let mut found_zip64 = false;
            while extra_at < extra.len() {
                if extra.len() - extra_at < 4 {
                    // HAP alignment tools append zero padding without a TLV header.
                    if extra[extra_at..].iter().all(|byte| *byte == 0) {
                        break;
                    }
                    return Err(invalid("truncated ZIP extra field header"));
                }
                let id = u16le(extra, extra_at);
                let n = u16le(extra, extra_at + 2) as usize;
                extra_at += 4;
                if n > extra.len() - extra_at {
                    return Err(invalid("truncated ZIP extra field value"));
                }
                if id == 1 && needs_zip64 {
                    found_zip64 = true;
                    let z = &extra[extra_at..extra_at + n];
                    let mut p = 0;
                    for value in [&mut size, &mut compressed_size, &mut local_header_offset] {
                        if *value == u32::MAX as u64 {
                            if z.len() - p < 8 {
                                return Err(invalid("truncated ZIP64 extra field"));
                            }
                            *value = u64le(z, p);
                            p += 8;
                        }
                    }
                    if disk == u16::MAX as u32 {
                        if z.len() - p < 4 {
                            return Err(invalid("truncated ZIP64 disk field"));
                        }
                        disk = u32le(z, p);
                    }
                }
                extra_at += n;
            }
            if needs_zip64 && !found_zip64 {
                return Err(invalid("missing ZIP64 entry extra field"));
            }
            if disk != 0 {
                return Err(HapError::Unsupported("multi-disk ZIP entry".into()));
            }
            check_range(eocd.central_directory.offset, local_header_offset, 30)?;
            let local = source.read(local_header_offset, 30)?;
            if u32le(&local, 0) != 0x04034b50
                || u16le(&local, 8) != u16le(&h, 10)
                || u16le(&local, 6) != flags
            {
                return Err(invalid(format!(
                    "entry {index} local header does not match directory"
                )));
            }
            let local_name_len = u16le(&local, 26) as u64;
            let data_offset = local_header_offset
                .checked_add(30 + local_name_len + u16le(&local, 28) as u64)
                .ok_or_else(|| invalid("local header offset overflow"))?;
            check_range(eocd.central_directory.offset, data_offset, compressed_size)?;
            if source.read(local_header_offset + 30, local_name_len)? != raw_name {
                return Err(invalid(format!(
                    "entry {index} local path does not match directory"
                )));
            }
            entries.push(HapEntry {
                index,
                name,
                raw_name,
                size,
                compressed_size,
                compression: u16le(&h, 10),
                crc32: u32le(&h, 16),
                flags,
                is_directory: tail[..name_len as usize].ends_with(b"/"),
                local_header_offset,
                central_directory_range: ByteRange { offset: at, length },
                data_range: ByteRange {
                    offset: data_offset,
                    length: compressed_size,
                },
                comment: tail[(name_len + extra_len) as usize..].to_vec(),
            });
            at += length;
        }
        if at != end {
            return Err(invalid(
                "central directory size/count mismatch or unsupported trailing records",
            ));
        }
        Ok(Self {
            source,
            eocd,
            entries,
        })
    }
    pub fn source(&self) -> &Source {
        &self.source
    }
    pub fn eocd(&self) -> &EndOfCentralDirectory {
        &self.eocd
    }
    pub fn entries(&self) -> &[HapEntry] {
        &self.entries
    }
    pub fn entry(&self, index: usize) -> Option<&HapEntry> {
        self.entries.get(index)
    }
    /// Returns every matching entry, including duplicate names, in directory order.
    pub fn entries_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a HapEntry> {
        self.entries.iter().filter(move |entry| entry.name == name)
    }
    /// Writes decompressed bytes without interpreting entry names as filesystem paths.
    /// On errors the caller's writer may contain a partial result and must discard it.
    pub fn extract_entry(
        &self,
        index: usize,
        writer: &mut impl Write,
        max_bytes: u64,
    ) -> Result<u64, HapError> {
        let entry = self.entry(index).ok_or(HapError::MissingEntry(index))?;
        if entry.size > max_bytes {
            return Err(HapError::Limit(format!(
                "entry {index} is {} bytes; limit {max_bytes}",
                entry.size
            )));
        }
        if entry.flags & (1 | 0x40) != 0 {
            return Err(HapError::Unsupported("encrypted ZIP entry".into()));
        }
        let source = self
            .source
            .view(entry.data_range.offset, entry.data_range.length)?;
        match entry.compression {
            0 => {
                if entry.size != entry.compressed_size {
                    return Err(invalid("stored entry size mismatch"));
                }
                copy_checked(source.cursor(), writer, entry)
            }
            8 => {
                let mut decoder = flate2::read::DeflateDecoder::new(source.cursor());
                let count = copy_checked(&mut decoder, writer, entry)?;
                if decoder.total_in() != entry.compressed_size {
                    return Err(invalid("deflate compressed size mismatch"));
                }
                Ok(count)
            }
            method => Err(HapError::Unsupported(format!(
                "ZIP compression method {method}"
            ))),
        }
    }
    pub fn read_entry(&self, index: usize, max_bytes: u64) -> Result<Vec<u8>, HapError> {
        let mut bytes = Vec::new();
        self.extract_entry(index, &mut bytes, max_bytes)?;
        Ok(bytes)
    }
    pub fn config(&self) -> Result<Option<HapConfig>, HapError> {
        let mut matches = self.entries_named(ENTRY_MODULE_JSON);
        let Some(entry) = matches.next() else {
            return Ok(None);
        };
        if matches.next().is_some() {
            return Err(invalid("ambiguous duplicate module.json entries"));
        }
        HapConfig::parse(&self.read_entry(entry.index, MAX_METADATA_BYTES)?).map(Some)
    }
    pub fn sign_blocks(&self) -> Result<Option<HapSignBlocks>, HapError> {
        let sign = HapSignBlocks::parse(&self.source, &self.eocd)?;
        if let Some(sign) = &sign {
            for entry in &self.entries {
                if entry.data_range.end()? > sign.range.offset {
                    return Err(invalid("signing block overlaps ZIP entry data"));
                }
            }
        }
        Ok(sign)
    }
}
fn copy_checked(
    mut reader: impl Read,
    writer: &mut impl Write,
    entry: &HapEntry,
) -> Result<u64, HapError> {
    let mut buffer = [0; 64 * 1024];
    let mut count = 0u64;
    let mut crc = crc32fast::Hasher::new();
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        count = count
            .checked_add(n as u64)
            .ok_or_else(|| invalid("extracted size overflow"))?;
        if count > entry.size {
            return Err(invalid("decompressed data exceeds declared entry size"));
        }
        crc.update(&buffer[..n]);
        writer.write_all(&buffer[..n])?;
    }
    if count != entry.size {
        return Err(invalid("decompressed entry is truncated"));
    }
    if crc.finalize() != entry.crc32 {
        return Err(invalid("entry CRC32 mismatch"));
    }
    Ok(count)
}
fn decode_cp437(bytes: &[u8]) -> String {
    // ZIP's legacy filename encoding, independent of the machine locale.
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■ ";
    let table: Vec<char> = HIGH.chars().collect();
    bytes
        .iter()
        .map(|&b| {
            if b < 128 {
                b as char
            } else {
                table[(b - 128) as usize]
            }
        })
        .collect()
}
