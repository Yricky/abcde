//! Lazy, host-independent reader for legacy and RestoolV2 resource indexes.
//!
//! Opening reads the header and qualifier/table descriptors only. ID mappings,
//! resource metadata and values are fetched separately; no payload map is built.
mod v2;

use crate::source::{Source, check_range};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteRange {
    pub offset: u64,
    pub length: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResIndexHeader {
    /// All 128 bytes, including padding, preserved exactly.
    pub version: Vec<u8>,
    pub file_size: u32,
    pub limit_key_config_count: u32,
}
impl ResIndexHeader {
    pub fn version_text(&self) -> String {
        String::from_utf8_lossy(self.version.split(|b| *b == 0).next().unwrap_or_default())
            .into_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ResType(pub u32);
impl ResType {
    pub const ELEMENT: Self = Self(0);
    pub const RAW: Self = Self(6);
    pub const INTEGER: Self = Self(8);
    pub const STRING: Self = Self(9);
    pub const STRARRAY: Self = Self(10);
    pub const INTARRAY: Self = Self(11);
    pub const BOOLEAN: Self = Self(12);
    pub const COLOR: Self = Self(14);
    pub const ID: Self = Self(15);
    pub const THEME: Self = Self(16);
    pub const PLURAL: Self = Self(17);
    pub const FLOAT: Self = Self(18);
    pub const MEDIA: Self = Self(19);
    pub const PROF: Self = Self(20);
    pub const PATTERN: Self = Self(21);
    /// RestoolV2's current enum value; retain the legacy Kotlin value above.
    pub const PATTERN_V2: Self = Self(22);
    pub const SYMBOL: Self = Self(23);
    pub const RES: Self = Self(24);
    pub fn name(self) -> String {
        match self {
            Self::ELEMENT => "ELEMENT",
            Self::RAW => "RAW",
            Self::INTEGER => "INTEGER",
            Self::STRING => "STRING",
            Self::STRARRAY => "STRARRAY",
            Self::INTARRAY => "INTARRAY",
            Self::BOOLEAN => "BOOLEAN",
            Self::COLOR => "COLOR",
            Self::ID => "ID",
            Self::THEME => "THEME",
            Self::PLURAL => "PLURAL",
            Self::FLOAT => "FLOAT",
            Self::MEDIA => "MEDIA",
            Self::PROF => "PROF",
            Self::PATTERN | Self::PATTERN_V2 => "PATTERN",
            Self::SYMBOL => "SYMBOL",
            Self::RES => "RES",
            Self(value) => return format!("UNKNOWN{value}"),
        }
        .into()
    }
}
impl fmt::Display for ResType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyParam {
    pub raw: u64,
    pub key_type: u32,
    pub value: u32,
}
impl KeyParam {
    pub const TYPE_LANGUAGE: u32 = 0;
    pub const TYPE_REGION: u32 = 1;
    pub const TYPE_RESOLUTION: u32 = 2;
    pub const TYPE_ORIENTATION: u32 = 3;
    pub const TYPE_DEVICETYPE: u32 = 4;
    pub const TYPE_SCRIPT: u32 = 5;
    pub const TYPE_NIGHTMODE: u32 = 6;
    pub const TYPE_MCC: u32 = 7;
    pub const TYPE_MNC: u32 = 8;
    pub const TYPE_RESERVER: u32 = 9;
    pub const TYPE_INPUTDEVICE: u32 = 10;
    pub fn from_raw(raw: u64) -> Self {
        Self {
            raw,
            key_type: raw as u32,
            value: (raw >> 32) as u32,
        }
    }
    pub fn description(self) -> String {
        match (self.key_type, self.value) {
            (Self::TYPE_LANGUAGE | Self::TYPE_REGION, value) => value
                .to_be_bytes()
                .into_iter()
                .filter(|b| *b != 0)
                .map(char::from)
                .collect(),
            (Self::TYPE_ORIENTATION, 0) => "vertical".into(),
            (Self::TYPE_ORIENTATION, _) => "horizontal".into(),
            (Self::TYPE_NIGHTMODE, 0) => "dark".into(),
            (Self::TYPE_NIGHTMODE, _) => "light".into(),
            (Self::TYPE_DEVICETYPE, value) => match value {
                0 => "phone",
                1 => "tablet",
                2 => "car",
                4 => "tv",
                6 => "wearable",
                7 => "2in1",
                _ => return format!("device{value}"),
            }
            .into(),
            (Self::TYPE_RESOLUTION, value) => match value {
                120 => "sdpi",
                160 => "mdpi",
                240 => "ldpi",
                320 => "xldpi",
                480 => "xxldpi",
                640 => "xxxldpi",
                _ => return format!("dpi{value}"),
            }
            .into(),
            (Self::TYPE_MCC, value) => format!("mcc{value}"),
            (Self::TYPE_MNC, value) => format!("mnc{value}"),
            (kind, value) => format!("t{kind}v{value}"),
        }
    }
}
pub fn limit_key(params: &[KeyParam]) -> String {
    if params.is_empty() {
        return "base".into();
    }
    let mut text = String::new();
    for param in params {
        if matches!(param.key_type, KeyParam::TYPE_MNC | KeyParam::TYPE_REGION) {
            text.push('_');
        } else if !text.is_empty() {
            text.push('-');
        }
        text.push_str(&param.description());
    }
    text
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexString {
    pub raw: String,
    pub res_type: Option<ResType>,
    pub file_name: String,
}
impl IndexString {
    pub fn new(raw: impl Into<String>) -> Self {
        let raw = raw.into();
        let res_type = if raw.starts_with("$media:") {
            Some(ResType::MEDIA)
        } else if raw.starts_with("$string:") {
            Some(ResType::STRING)
        } else if raw.starts_with("$color:") {
            Some(ResType::COLOR)
        } else {
            None
        };
        let file_name = raw
            .split_once(':')
            .map_or(raw.as_str(), |(_, name)| name)
            .to_owned();
        Self {
            raw,
            res_type,
            file_name,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LimitKeyConfig {
    pub range: ByteRange,
    pub id_set_range: ByteRange,
    pub id_set_offset: u32,
    pub id_count: u32,
    pub key_params: Vec<KeyParam>,
    /// V2 qualifier identity, independent of the physical KEYS ordering.
    pub config_id: Option<u32>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdOffset {
    pub id: u32,
    pub offset: u32,
    pub range: ByteRange,
}

#[derive(Debug, Clone)]
pub struct ResourceIndex {
    source: Source,
    header: ResIndexHeader,
    groups: Vec<LimitKeyConfig>,
    items_start: u64,
    v2: Option<v2::V2Index>,
}
impl ResourceIndex {
    pub fn new(source: Source) -> Result<Self> {
        let raw = source.read(0, 136).context("resource index header")?;
        let header = ResIndexHeader {
            version: raw[..128].to_vec(),
            file_size: le32(&raw[128..]),
            limit_key_config_count: le32(&raw[132..]),
        };
        ensure!(
            header.file_size as u64 == source.len(),
            "resource index declared size {} differs from source {}",
            header.file_size,
            source.len()
        );
        if header.version.starts_with(b"RestoolV2") {
            return v2::open(source, header);
        }
        ensure!(
            !header.version.starts_with(b"RestoolV"),
            "unsupported resource index version"
        );
        let mut offset = 136;
        check_range(
            source.len(),
            offset,
            u64::from(header.limit_key_config_count) * 20,
        )
        .context("resource index group count")?;
        let mut groups = Vec::new();
        for _ in 0..header.limit_key_config_count {
            let start = offset;
            let bytes = source.read(offset, 12)?;
            ensure!(&bytes[..4] == b"KEYS", "missing KEYS at {offset:#x}");
            let id_set_offset = le32(&bytes[4..]);
            let count = le32(&bytes[8..]);
            offset += 12;
            check_range(source.len(), offset, u64::from(count) * 8)
                .context("qualifier key count")?;
            let mut key_params = Vec::new();
            for _ in 0..count {
                let key = source.read(offset, 8)?;
                key_params.push(KeyParam::from_raw(u64::from_le_bytes(
                    key.try_into().unwrap(),
                )));
                offset += 8;
            }
            groups.push(LimitKeyConfig {
                range: ByteRange {
                    offset: start,
                    length: offset - start,
                },
                id_set_range: ByteRange {
                    offset: 0,
                    length: 0,
                },
                id_set_offset,
                config_id: None,
                id_count: 0,
                key_params,
            });
        }
        // IDSS blocks are contiguous after KEYS, but KEYS may reference them in any order.
        let mut seen = std::collections::BTreeSet::new();
        let mut groups_by_offset = std::collections::BTreeMap::<u64, Vec<usize>>::new();
        for (index, group) in groups.iter().enumerate() {
            groups_by_offset
                .entry(u64::from(group.id_set_offset))
                .or_default()
                .push(index);
        }
        for _ in 0..header.limit_key_config_count {
            let bytes = source.read(offset, 8)?;
            ensure!(&bytes[..4] == b"IDSS", "missing IDSS at {offset:#x}");
            let count = le32(&bytes[4..]);
            let length = 8 + u64::from(count) * 8;
            check_range(source.len(), offset, length).context("IDSS count")?;
            let matches = groups_by_offset
                .get(&offset)
                .context("IDSS has no qualifier group")?;
            for &index in matches {
                let group = &mut groups[index];
                group.id_set_range = ByteRange { offset, length };
                group.id_count = count;
            }
            seen.insert(offset);
            offset += length;
        }
        ensure!(
            groups
                .iter()
                .all(|g| seen.contains(&u64::from(g.id_set_offset))),
            "KEYS references an invalid IDSS offset"
        );
        Ok(Self {
            source,
            header,
            groups,
            items_start: offset,
            v2: None,
        })
    }
    pub fn header(&self) -> &ResIndexHeader {
        &self.header
    }
    pub fn groups(&self) -> &[LimitKeyConfig] {
        &self.groups
    }
    pub fn source(&self) -> &Source {
        &self.source
    }
    pub fn items_range(&self) -> ByteRange {
        ByteRange {
            offset: self.items_start,
            length: self.source.len() - self.items_start,
        }
    }
    pub fn mappings(&self, group: usize) -> Result<impl Iterator<Item = Result<IdOffset>> + '_> {
        let config = self
            .groups
            .get(group)
            .context("qualifier group index out of bounds")?;
        Ok((0..config.id_count).map(move |index| self.mapping(group, index)))
    }
    pub fn mapping(&self, group: usize, index: u32) -> Result<IdOffset> {
        if let Some(v2) = &self.v2 {
            return v2.mapping(self, group, index);
        }
        let config = self
            .groups
            .get(group)
            .context("qualifier group index out of bounds")?;
        ensure!(index < config.id_count, "ID mapping index out of bounds");
        let offset = config.id_set_range.offset + 8 + u64::from(index) * 8;
        let raw = self.source.read(offset, 8)?;
        let item_offset = le32(&raw[4..]);
        ensure!(
            u64::from(item_offset) >= self.items_start,
            "resource item points into index tables"
        );
        check_range(self.source.len(), u64::from(item_offset), 16)
            .context("resource item offset")?;
        Ok(IdOffset {
            id: le32(&raw),
            offset: item_offset,
            range: ByteRange { offset, length: 8 },
        })
    }
    pub fn item(&self, group: usize, mapping: &IdOffset) -> Result<ResourceItem> {
        if let Some(v2) = &self.v2 {
            return v2.item(self, group, mapping);
        }
        let config = self
            .groups
            .get(group)
            .context("qualifier group index out of bounds")?;
        let offset = u64::from(mapping.offset);
        ensure!(
            offset >= self.items_start,
            "resource item points into index tables"
        );
        let prefix = self.source.read(offset, 14)?;
        let size = le32(&prefix);
        let res_type = ResType(le32(&prefix[4..]));
        let id = le32(&prefix[8..]);
        ensure!(
            id == mapping.id,
            "resource item ID differs from IDSS mapping"
        );
        let data_size = u64::from(le16(&prefix[12..]));
        let name_size_offset = offset + 14 + data_size;
        let name_size = u64::from(le16(&self.source.read(name_size_offset, 2)?));
        let length = 16 + data_size + name_size;
        // Legacy WriteResItem stores the bytes following the u32 size word.
        // Keep the public range inclusive of that word and validate both lengths.
        ensure!(
            u64::from(size) + 4 == length,
            "resource item payload size {size} plus its 4-byte size field differs from encoded size {length}"
        );
        check_range(self.source.len(), offset, length)?;
        let name_raw = read_terminated(
            &self.source,
            name_size_offset + 2,
            name_size,
            "resource name",
        )?;
        let file_name = String::from_utf8_lossy(&name_raw).into_owned();
        Ok(ResourceItem {
            source: self.source.clone(),
            nul_terminated: true,
            id,
            res_type,
            file_name,
            name_raw,
            group,
            key_params: config.key_params.clone(),
            limit_key: limit_key(&config.key_params),
            range: ByteRange { offset, length },
            data_range: ByteRange {
                offset: offset + 14,
                length: data_size,
            },
            name_range: ByteRange {
                offset: name_size_offset + 2,
                length: name_size,
            },
        })
    }
    pub fn items(&self) -> impl Iterator<Item = Result<ResourceItem>> + '_ {
        self.groups
            .iter()
            .enumerate()
            .flat_map(move |(group, config)| {
                (0..config.id_count).map(move |index| {
                    self.mapping(group, index)
                        .and_then(|mapping| self.item(group, &mapping))
                })
            })
    }
    pub fn variants(&self, id: u32) -> Result<Vec<ResourceItem>> {
        if let Some(v2) = &self.v2 {
            return v2.variants(self, id);
        }
        let mut result = Vec::new();
        for (group, config) in self.groups.iter().enumerate() {
            for index in 0..config.id_count {
                let mapping = self.mapping(group, index)?;
                if mapping.id == id {
                    result.push(self.item(group, &mapping)?);
                }
            }
        }
        Ok(result)
    }
    pub fn find(&self, reference: &IndexString) -> Result<Vec<ResourceItem>> {
        if let Some(v2) = &self.v2 {
            return v2.find(self, reference);
        }
        let Some(kind) = reference.res_type else {
            return Ok(Vec::new());
        };
        let mut result = Vec::new();
        for item in self.items() {
            let item = item?;
            if item.res_type == kind && item.file_name == reference.file_name {
                result.push(item);
            }
        }
        Ok(result)
    }
}

#[derive(Debug, Clone)]
pub struct ResourceItem {
    source: Source,
    nul_terminated: bool,
    pub id: u32,
    pub res_type: ResType,
    pub file_name: String,
    pub name_raw: Vec<u8>,
    pub group: usize,
    pub key_params: Vec<KeyParam>,
    pub limit_key: String,
    pub range: ByteRange,
    /// Encoded value bytes. Legacy includes a final NUL; V2 is length-delimited.
    pub data_range: ByteRange,
    pub name_range: ByteRange,
}
impl ResourceItem {
    pub fn data(&self) -> Result<ResourceData> {
        ResourceData::new(self.res_type, self.raw_data()?)
    }
    pub fn raw_data(&self) -> Result<Vec<u8>> {
        if self.nul_terminated {
            read_terminated(
                &self.source,
                self.data_range.offset,
                self.data_range.length,
                "resource data",
            )
        } else {
            Ok(self
                .source
                .read(self.data_range.offset, self.data_range.length)?)
        }
    }
    /// Resolve the module-relative package path without accessing a filesystem.
    pub fn media_association(
        &self,
        module_name: &str,
        exists: impl FnOnce(&str) -> bool,
    ) -> Result<MediaAssociation> {
        if self.res_type != ResType::MEDIA {
            return Ok(MediaAssociation {
                path: None,
                status: MediaStatus::NotMedia,
            });
        }
        let raw = self.raw_data()?;
        let text = std::str::from_utf8(&raw).context("media path is not UTF-8")?;
        let prefix = format!("{module_name}/");
        let Some(path) = text.strip_prefix(&prefix) else {
            return Ok(MediaAssociation {
                path: None,
                status: MediaStatus::ModuleMismatch,
            });
        };
        if path.is_empty()
            || path.starts_with('/')
            || path.contains('\\')
            || path.split('/').any(|part| part == ".." || part == ".")
        {
            return Ok(MediaAssociation {
                path: Some(path.into()),
                status: MediaStatus::InvalidPath,
            });
        }
        Ok(MediaAssociation {
            path: Some(path.into()),
            status: if exists(path) {
                MediaStatus::Found
            } else {
                MediaStatus::Missing
            },
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaStatus {
    NotMedia,
    ModuleMismatch,
    InvalidPath,
    Found,
    Missing,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaAssociation {
    pub path: Option<String>,
    pub status: MediaStatus,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ResourceValue {
    String(String),
    Color(String),
    StringArray(Vec<String>),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceData {
    pub raw: Vec<u8>,
    pub value: ResourceValue,
}
impl ResourceData {
    pub fn new(kind: ResType, raw: Vec<u8>) -> Result<Self> {
        let value = if kind == ResType::STRARRAY {
            let mut offset = 0;
            let mut strings = Vec::new();
            while offset < raw.len() {
                ensure!(
                    raw.len() - offset >= 2,
                    "truncated string-array length at {offset}"
                );
                let length = usize::from(le16(&raw[offset..]));
                offset += 2;
                let end = offset
                    .checked_add(length)
                    .context("string-array length overflow")?;
                ensure!(end < raw.len(), "string-array item exceeds payload");
                ensure!(raw[end] == 0, "string-array item lacks NUL terminator");
                strings.push(String::from_utf8_lossy(&raw[offset..end]).into_owned());
                offset = end + 1;
            }
            ResourceValue::StringArray(strings)
        } else if kind == ResType::COLOR {
            ResourceValue::Color(String::from_utf8_lossy(&raw).into_owned())
        } else {
            ResourceValue::String(String::from_utf8_lossy(&raw).into_owned())
        };
        Ok(Self { raw, value })
    }
    pub fn as_string(&self) -> String {
        match &self.value {
            ResourceValue::String(value) | ResourceValue::Color(value) => value.clone(),
            ResourceValue::StringArray(values) => format!("[{}]", values.join(", ")),
        }
    }
}
fn read_terminated(source: &Source, offset: u64, length: u64, label: &str) -> Result<Vec<u8>> {
    if length == 0 {
        return Ok(Vec::new());
    }
    let mut raw = source
        .read(offset, length)
        .with_context(|| label.to_owned())?;
    if raw.pop() != Some(0) {
        bail!("{label} lacks NUL terminator");
    }
    Ok(raw)
}
fn le32(raw: &[u8]) -> u32 {
    u32::from_le_bytes(raw[..4].try_into().unwrap())
}
fn le16(raw: &[u8]) -> u16 {
    u16::from_le_bytes(raw[..2].try_into().unwrap())
}
