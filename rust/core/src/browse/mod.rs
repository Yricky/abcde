//! Read-only, on-demand ABC inspection, independent of the decompiler's indexes.
//! Ranges are half-open byte offsets in the original source. References retain
//! their kind and offset; inspecting a record never recursively follows them.
mod debug;
mod display;
mod literal;
mod ranges;
pub use debug::*;
pub use display::*;
pub use literal::*;
pub use ranges::*;

use crate::{
    abc::Header,
    reader::Reader,
    source::{ByteSource, Source, check_range},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

const MAX_ITEMS: usize = 1_000_000;
const MAX_ALLOCATION: usize = 64 * 1024 * 1024;

struct Budget(usize);
impl Budget {
    fn new() -> Self {
        Self(MAX_ALLOCATION)
    }
    fn charge(&mut self, size: usize) -> Result<()> {
        self.0 = self
            .0
            .checked_sub(size)
            .context("resource_limit: browsing query exceeds 64 MiB allocation budget")?;
        Ok(())
    }
    fn items<T>(&mut self, n: usize) -> Result<()> {
        ensure!(n <= MAX_ITEMS, "resource_limit: too many browsing items");
        self.charge(
            n.checked_mul(std::mem::size_of::<T>())
                .context("allocation overflow")?,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ByteRange {
    pub start: u32,
    pub end: u32,
}
impl ByteRange {
    pub fn len(self) -> u32 {
        self.end - self.start
    }
    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
    pub fn contains(self, offset: u32) -> bool {
        self.start <= offset && offset < self.end
    }
}
#[derive(Debug, Clone, Copy, Serialize)]
pub struct IndexTable {
    pub offset: u32,
    pub count: u32,
}
impl IndexTable {
    /// Removed literal/field/prototype tables in modern dynamic ABC files use
    /// the pair (u32::MAX, u32::MAX), not an enormous active index.
    pub fn is_available(self) -> bool {
        self.offset != u32::MAX || self.count != u32::MAX
    }
}
#[derive(Debug, Serialize)]
pub struct BrowseHeader {
    pub magic: [u8; 8],
    pub version: [u8; 4],
    pub version_string: String,
    pub fields: Header,
    pub classes: IndexTable,
    pub line_number_programs: IndexTable,
    pub literals: IndexTable,
    pub foreign: ByteRange,
}
#[derive(Debug, Clone, Serialize)]
pub struct IndexRegion {
    pub range: ByteRange,
    pub header_range: ByteRange,
    pub classes: IndexTable,
    pub method_string_literals: IndexTable,
    pub fields: IndexTable,
    pub prototypes: IndexTable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind {
    Class,
    Field,
    Method,
    String,
    Prototype,
    Annotation,
    ParameterAnnotations,
    Code,
    DebugInfo,
    LiteralArray,
    Module,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct Reference {
    pub kind: ObjectKind,
    pub offset: u32,
}
#[derive(Debug, Clone, Serialize)]
pub struct StringRecord {
    pub range: ByteRange,
    pub value: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct FieldType {
    pub raw: u32,
    pub primitive: Option<&'static str>,
    pub class: Option<Reference>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Tag {
    pub range: ByteRange,
    pub id: u8,
    pub name: &'static str,
    pub value: Option<u32>,
    pub interfaces: Vec<u16>,
    pub reference: Option<Reference>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ClassRecord {
    pub range: ByteRange,
    pub descriptor: String,
    pub name: String,
    pub foreign: bool,
    pub super_class: Option<Reference>,
    pub access_flags: Option<u32>,
    pub tags: Vec<Tag>,
    pub fields: Vec<FieldRecord>,
    pub methods: Vec<MethodRecord>,
}
#[derive(Debug, Clone, Serialize)]
pub struct FieldRecord {
    pub range: ByteRange,
    pub foreign: bool,
    pub class_index: u16,
    pub type_index: u16,
    pub field_type: FieldType,
    pub name_offset: u32,
    pub name: String,
    pub access_flags: u32,
    pub tags: Vec<Tag>,
}
impl FieldRecord {
    /// Raw two's-complement bits for INT_VALUE, or the u32 VALUE payload.
    pub fn value(&self) -> Option<u32> {
        self.tags
            .iter()
            .find(|t| matches!(t.id, 1 | 2))
            .and_then(|t| t.value)
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct MethodRecord {
    pub range: ByteRange,
    pub foreign: bool,
    pub class_index: u16,
    pub declaring_type: FieldType,
    pub prototype_index: u16,
    pub prototype: Option<Reference>,
    pub name_offset: u32,
    pub name: String,
    pub index_data: u32,
    /// Kotlin's metadata interpretation (low 16 bits). Raw index_data is authoritative.
    pub header_index: u16,
    /// Kotlin's metadata interpretation (bits 16..23), independent of engine calling semantics.
    pub function_kind: u8,
    pub tags: Vec<Tag>,
}
impl MethodRecord {
    pub fn reference(&self, kind: ObjectKind) -> Option<Reference> {
        self.tags
            .iter()
            .filter_map(|t| t.reference)
            .find(|r| r.kind == kind)
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct Prototype {
    pub range: ByteRange,
    pub return_type: &'static str,
    pub parameter_types: Vec<&'static str>,
}
#[derive(Debug, Clone, Serialize)]
pub struct AnnotationElement {
    pub name_offset: u32,
    pub name: String,
    pub raw_value: u32,
    pub type_tag: u8,
    pub type_name: String,
    pub reference: Option<Reference>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Annotation {
    pub range: ByteRange,
    pub class_index: u16,
    pub annotation_type: FieldType,
    pub elements: Vec<AnnotationElement>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ParameterAnnotations {
    pub range: ByteRange,
    pub parameters: Vec<Vec<Reference>>,
}
#[derive(Debug, Serialize)]
pub struct CodeRecord {
    pub range: ByteRange,
    pub instructions: ByteRange,
    pub num_vregs: u32,
    pub num_args: u32,
    pub tries: Vec<crate::abc::TryRegion>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Checksum {
    pub expected: u32,
    pub actual: u32,
    pub matches: bool,
    pub range: ByteRange,
}

#[derive(Debug, Clone)]
pub struct AbcBrowser {
    source: Source,
}
impl AbcBrowser {
    pub fn from_source(source: Source) -> Result<Self> {
        let browser = Self { source };
        browser.header()?;
        Ok(browser)
    }
    pub fn parse(bytes: Vec<u8>) -> Result<Self> {
        Self::from_source(Source::memory(bytes))
    }
    pub fn source(&self) -> &Source {
        &self.source
    }
    pub fn is_valid_offset(&self, offset: u32) -> bool {
        offset >= 60 && u64::from(offset) < self.source.len()
    }
    fn reader(&self, offset: u32) -> Result<Reader<'_>> {
        ensure!(
            self.is_valid_offset(offset),
            "invalid ABC object offset {offset:#x}"
        );
        Reader::new(&self.source, offset as usize)
    }
    fn reference(&self, kind: ObjectKind, offset: u32) -> Result<Reference> {
        ensure!(
            self.is_valid_offset(offset),
            "invalid {kind:?} reference {offset:#x}"
        );
        Ok(Reference { kind, offset })
    }
    fn range(&self, start: u32, end: usize) -> Result<ByteRange> {
        let end = u32::try_from(end).context("range exceeds u32")?;
        ensure!(start <= end, "reversed range");
        check_range(self.source.len(), u64::from(start), u64::from(end - start))?;
        Ok(ByteRange { start, end })
    }
    fn validate_table(&self, table: IndexTable, width: u64) -> Result<()> {
        if table.count != 0 {
            ensure!(table.offset >= 60, "index overlaps ABC header");
        }
        check_range(
            self.source.len(),
            u64::from(table.offset),
            u64::from(table.count) * width,
        )?;
        Ok(())
    }
    pub fn header(&self) -> Result<BrowseHeader> {
        let mut r = Reader::new(&self.source, 0)?;
        let magic: [u8; 8] = r.take(8)?.try_into()?;
        ensure!(&magic == b"PANDA\0\0\0", "invalid ABC magic");
        let checksum = r.u32()?;
        let version: [u8; 4] = r.take(4)?.try_into()?;
        ensure!(
            crate::abc::SUPPORTED_ABC_VERSIONS.contains(&version),
            "unsupported ABC version {}.{}.{}.{}",
            version[0],
            version[1],
            version[2],
            version[3]
        );
        let fields = Header {
            checksum,
            file_size: r.u32()?,
            foreign_offset: r.u32()?,
            foreign_size: r.u32()?,
            class_count: r.u32()?,
            class_index_offset: r.u32()?,
            line_number_program_count: r.u32()?,
            line_number_program_index_offset: r.u32()?,
            reserved_literal_count: r.u32()?,
            reserved_literal_offset: r.u32()?,
            region_count: r.u32()?,
            region_index_offset: r.u32()?,
        };
        ensure!(
            u64::from(fields.file_size) == self.source.len() && fields.file_size >= 60,
            "ABC file size mismatch"
        );
        let foreign_end = fields
            .foreign_offset
            .checked_add(fields.foreign_size)
            .context("foreign range overflow")?;
        let foreign = self.range(fields.foreign_offset, foreign_end as usize)?;
        if !foreign.is_empty() {
            ensure!(foreign.start >= 60, "foreign range overlaps ABC header");
        }
        let classes = IndexTable {
            offset: fields.class_index_offset,
            count: fields.class_count,
        };
        let line_number_programs = IndexTable {
            offset: fields.line_number_program_index_offset,
            count: fields.line_number_program_count,
        };
        let literals = IndexTable {
            offset: fields.reserved_literal_offset,
            count: fields.reserved_literal_count,
        };
        for table in [classes, line_number_programs] {
            self.validate_table(table, 4)?;
        }
        if literals.is_available() {
            self.validate_table(literals, 4)?;
        }
        self.validate_table(
            IndexTable {
                offset: fields.region_index_offset,
                count: fields.region_count,
            },
            40,
        )?;
        Ok(BrowseHeader {
            magic,
            version,
            version_string: version
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join("."),
            fields,
            classes,
            line_number_programs,
            literals,
            foreign,
        })
    }
    /// Bounded page of raw u32 entries; class tables also contain primitive IDs.
    pub fn index_entries(&self, table: IndexTable, start: u32, count: u32) -> Result<Vec<u32>> {
        ensure!(table.is_available(), "index table is reserved/unavailable");
        self.validate_table(table, 4)?;
        ensure!(
            start <= table.count && count <= table.count - start && count as usize <= MAX_ITEMS,
            "invalid index page"
        );
        if count == 0 {
            return Ok(Vec::new());
        }
        let offset = u64::from(table.offset) + u64::from(start) * 4;
        let mut r = Reader::new(&self.source, usize::try_from(offset)?)?;
        (0..count).map(|_| r.u32()).collect()
    }
    pub fn region(&self, index: u32) -> Result<IndexRegion> {
        let h = self.header()?;
        ensure!(index < h.fields.region_count, "region index out of bounds");
        let offset = u64::from(h.fields.region_index_offset) + u64::from(index) * 40;
        let mut r = Reader::new(&self.source, usize::try_from(offset)?)?;
        let start = r.u32()?;
        let end = r.u32()?;
        let range = self.range(start, end as usize)?;
        let mut table = || -> Result<IndexTable> {
            Ok(IndexTable {
                count: r.u32()?,
                offset: r.u32()?,
            })
        };
        let classes = table()?;
        let method_string_literals = table()?;
        let fields = table()?;
        let prototypes = table()?;
        for t in [classes, method_string_literals] {
            self.validate_table(t, 4)?;
        }
        for t in [fields, prototypes] {
            if t.is_available() {
                self.validate_table(t, 4)?;
            }
        }
        Ok(IndexRegion {
            range,
            header_range: self.range(offset as u32, r.pos)?,
            classes,
            method_string_literals,
            fields,
            prototypes,
        })
    }
    pub fn region_at(&self, offset: u32) -> Result<IndexRegion> {
        let count = self.header()?.fields.region_count;
        ensure!(
            count as usize <= MAX_ITEMS,
            "resource_limit: too many regions"
        );
        for i in 0..count {
            let region = self.region(i)?;
            if region.range.contains(offset) {
                return Ok(region);
            }
        }
        bail!("object {offset:#x} has no index region")
    }
    pub fn resolve_index(&self, table: IndexTable, index: u32) -> Result<u32> {
        Ok(self.index_entries(table, index, 1)?[0])
    }
    pub fn resolve_msl(&self, owner_offset: u32, index: u32) -> Result<u32> {
        let value =
            self.resolve_index(self.region_at(owner_offset)?.method_string_literals, index)?;
        ensure!(
            self.is_valid_offset(value),
            "invalid MSL reference {value:#x}"
        );
        Ok(value)
    }
    pub fn field_type(&self, owner_offset: u32, index: u16) -> Result<FieldType> {
        let raw = self.resolve_index(self.region_at(owner_offset)?.classes, u32::from(index))?;
        let primitive = [
            "u1", "i8", "u8", "i16", "u16", "i32", "u32", "f32", "f64", "i64", "u64", "any",
        ]
        .get(raw as usize)
        .copied();
        let class = if primitive.is_none() {
            Some(self.reference(ObjectKind::Class, raw)?)
        } else {
            None
        };
        Ok(FieldType {
            raw,
            primitive,
            class,
        })
    }
    pub fn string(&self, offset: u32) -> Result<StringRecord> {
        self.string_budget(offset, &mut Budget::new())
    }
    fn string_budget(&self, offset: u32, budget: &mut Budget) -> Result<StringRecord> {
        let mut r = self.reader(offset)?;
        let units = r.uleb()? >> 1;
        // Includes temporary UTF-16 decoding storage and retained UTF-8.
        budget.charge(
            (units as usize)
                .checked_mul(5)
                .context("string allocation overflow")?,
        )?;
        let mut r = self.reader(offset)?;
        let value = r.string()?;
        Ok(StringRecord {
            range: self.range(offset, r.pos)?,
            value,
        })
    }
    pub fn is_foreign(&self, offset: u32) -> Result<bool> {
        Ok(self.header()?.foreign.contains(offset))
    }
    fn tags(&self, r: &mut Reader<'_>, kind: ObjectKind, budget: &mut Budget) -> Result<Vec<Tag>> {
        let mut tags = Vec::new();
        loop {
            let start = r.pos as u32;
            let id = r.u8()?;
            if id == 0 {
                break;
            }
            ensure!(tags.len() < MAX_ITEMS, "too many tags");
            budget.items::<Tag>(1)?;
            let mut value = None;
            let mut interfaces = Vec::new();
            let mut reference = None;
            let (name, ref_kind) = match (kind, id) {
                (ObjectKind::Class, 1) => {
                    let n = r.uleb()?;
                    let n = r.count(n, 2, "interface")?;
                    budget.items::<u16>(n)?;
                    for _ in 0..n {
                        interfaces.push(r.u16()?);
                    }
                    ("interfaces", None)
                }
                (ObjectKind::Class | ObjectKind::Method, 2) => {
                    value = Some(u32::from(r.u8()?));
                    ("source_language", None)
                }
                (ObjectKind::Class | ObjectKind::Field | ObjectKind::Method, 3) => {
                    ("runtime_annotation", Some(ObjectKind::Annotation))
                }
                (ObjectKind::Class | ObjectKind::Field, 4) | (ObjectKind::Method, 6) => {
                    ("annotation", Some(ObjectKind::Annotation))
                }
                (ObjectKind::Class | ObjectKind::Field, 5) | (ObjectKind::Method, 9) => {
                    ("runtime_type_annotation", Some(ObjectKind::Annotation))
                }
                (ObjectKind::Class | ObjectKind::Field, 6) | (ObjectKind::Method, 8) => {
                    ("type_annotation", Some(ObjectKind::Annotation))
                }
                (ObjectKind::Class, 7) => ("source_file", Some(ObjectKind::String)),
                (ObjectKind::Field, 1) => {
                    value = Some(r.sleb()? as u32);
                    ("int_value", None)
                }
                (ObjectKind::Field, 2) => {
                    value = Some(r.u32()?);
                    ("value", None)
                }
                (ObjectKind::Method, 1) => ("code", Some(ObjectKind::Code)),
                (ObjectKind::Method, 4) => (
                    "runtime_parameter_annotations",
                    Some(ObjectKind::ParameterAnnotations),
                ),
                (ObjectKind::Method, 5) => ("debug_info", Some(ObjectKind::DebugInfo)),
                (ObjectKind::Method, 7) => (
                    "parameter_annotations",
                    Some(ObjectKind::ParameterAnnotations),
                ),
                _ => bail!("unknown {kind:?} tag {id:#x} at {start:#x}"),
            };
            if let Some(kind) = ref_kind {
                let off = r.u32()?;
                value = Some(off);
                reference = Some(self.reference(kind, off)?);
            }
            tags.push(Tag {
                range: self.range(start, r.pos)?,
                id,
                name,
                value,
                interfaces,
                reference,
            });
        }
        Ok(tags)
    }
    pub fn class(&self, offset: u32) -> Result<ClassRecord> {
        let mut budget = Budget::new();
        let descriptor = self.string_budget(offset, &mut budget)?;
        let name = descriptor
            .value
            .strip_prefix('L')
            .unwrap_or(&descriptor.value)
            .strip_suffix(';')
            .unwrap_or(
                descriptor
                    .value
                    .strip_prefix('L')
                    .unwrap_or(&descriptor.value),
            )
            .to_owned();
        budget.charge(name.len())?;
        let foreign = self.is_foreign(offset)?;
        let mut r = Reader::new(&self.source, descriptor.range.end as usize)?;
        let mut result = ClassRecord {
            range: descriptor.range,
            descriptor: descriptor.value,
            name,
            foreign,
            super_class: None,
            access_flags: None,
            tags: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
        };
        if foreign {
            ensure!(
                result.range.end <= self.header()?.foreign.end,
                "foreign class exceeds foreign range"
            );
            return Ok(result);
        }
        let super_offset = r.u32()?;
        if super_offset != 0 {
            result.super_class = Some(self.reference(ObjectKind::Class, super_offset)?);
        }
        result.access_flags = Some(r.uleb()?);
        let fields = r.uleb()?;
        let methods = r.uleb()?;
        result.tags = self.tags(&mut r, ObjectKind::Class, &mut budget)?;
        let fields = r.count(fields, 10, "field")?;
        budget.items::<FieldRecord>(fields)?;
        for _ in 0..fields {
            result
                .fields
                .push(self.field_from(&mut r, false, &mut budget)?);
        }
        let methods = r.count(methods, 10, "method")?;
        budget.items::<MethodRecord>(methods)?;
        for _ in 0..methods {
            result
                .methods
                .push(self.method_from(&mut r, false, &mut budget)?);
        }
        result.range = self.range(offset, r.pos)?;
        Ok(result)
    }
    pub fn field(&self, offset: u32) -> Result<FieldRecord> {
        self.field_from(
            &mut self.reader(offset)?,
            self.is_foreign(offset)?,
            &mut Budget::new(),
        )
    }
    fn field_from(
        &self,
        r: &mut Reader<'_>,
        foreign: bool,
        budget: &mut Budget,
    ) -> Result<FieldRecord> {
        let offset = r.pos as u32;
        let class_index = r.u16()?;
        let type_index = r.u16()?;
        let name_offset = r.u32()?;
        let name = self.string_budget(name_offset, budget)?.value;
        let access_flags = r.uleb()?;
        let tags = if foreign {
            Vec::new()
        } else {
            self.tags(r, ObjectKind::Field, budget)?
        };
        ensure!(
            tags.iter().filter(|t| matches!(t.id, 1 | 2)).count() <= 1,
            "duplicate field value"
        );
        let range = self.range(offset, r.pos)?;
        if foreign {
            ensure!(
                range.end <= self.header()?.foreign.end,
                "foreign field exceeds foreign range"
            );
        }
        Ok(FieldRecord {
            range,
            foreign,
            class_index,
            type_index,
            field_type: self.field_type(offset, type_index)?,
            name_offset,
            name,
            access_flags,
            tags,
        })
    }
    pub fn method(&self, offset: u32) -> Result<MethodRecord> {
        self.method_from(
            &mut self.reader(offset)?,
            self.is_foreign(offset)?,
            &mut Budget::new(),
        )
    }
    fn method_from(
        &self,
        r: &mut Reader<'_>,
        foreign: bool,
        budget: &mut Budget,
    ) -> Result<MethodRecord> {
        let offset = r.pos as u32;
        let class_index = r.u16()?;
        let prototype_index = r.u16()?;
        let name_offset = r.u32()?;
        let name = self.string_budget(name_offset, budget)?.value;
        let index_data = r.uleb()?;
        let tags = if foreign {
            Vec::new()
        } else {
            self.tags(r, ObjectKind::Method, budget)?
        };
        for id in [1, 5] {
            ensure!(
                tags.iter().filter(|t| t.id == id).count() <= 1,
                "duplicate method tag {id}"
            );
        }
        let table = self.region_at(offset)?.prototypes;
        let prototype = if table.is_available() && u32::from(prototype_index) < table.count {
            Some(self.reference(
                ObjectKind::Prototype,
                self.resolve_index(table, u32::from(prototype_index))?,
            )?)
        } else {
            None
        };
        let range = self.range(offset, r.pos)?;
        if foreign {
            ensure!(
                range.end <= self.header()?.foreign.end,
                "foreign method exceeds foreign range"
            );
        }
        Ok(MethodRecord {
            range,
            foreign,
            class_index,
            declaring_type: self.field_type(offset, class_index)?,
            prototype_index,
            prototype,
            name_offset,
            name,
            index_data,
            header_index: index_data as u16,
            function_kind: (index_data >> 16) as u8,
            tags,
        })
    }
    /// Decode the deprecated shorty structure without claiming whole-file old-version support.
    pub fn prototype(&self, offset: u32) -> Result<Prototype> {
        const TYPES: [&str; 14] = [
            "void", "u1", "i8", "u8", "i16", "u16", "i32", "u32", "f32", "f64", "i64", "u64",
            "ref", "any",
        ];
        let mut r = self.reader(offset)?;
        let mut types = Vec::new();
        loop {
            let word = r.u16()?;
            let mut remaining = word;
            while remaining != 0 {
                ensure!(types.len() < MAX_ITEMS, "too many prototype types");
                let nibble = remaining & 15;
                ensure!(
                    nibble > 0 && nibble <= 14,
                    "invalid prototype type nibble {nibble}"
                );
                types.push(TYPES[(nibble - 1) as usize]);
                remaining >>= 4;
            }
            if word >> 12 == 0 {
                break;
            }
        }
        ensure!(!types.is_empty(), "prototype has no return type");
        Ok(Prototype {
            range: self.range(offset, r.pos)?,
            return_type: types.remove(0),
            parameter_types: types,
        })
    }
    pub fn annotation(&self, offset: u32) -> Result<Annotation> {
        let mut budget = Budget::new();
        let mut r = self.reader(offset)?;
        let class_index = r.u16()?;
        let count = u32::from(r.u16()?);
        let count = r.count(count, 9, "annotation element")?;
        budget.items::<AnnotationElement>(count)?;
        let mut raw = Vec::with_capacity(count);
        for _ in 0..count {
            raw.push((r.u32()?, r.u32()?));
        }
        let mut elements = Vec::with_capacity(count);
        for (name_offset, raw_value) in raw {
            let type_tag = r.u8()?;
            let type_name = match type_tag {
                b'1' => "u1",
                b'2' => "i8",
                b'3' => "u8",
                b'4' => "i16",
                b'5' => "u16",
                b'6' => "i32",
                b'7' => "u32",
                b'8' => "i64",
                b'9' => "u64",
                b'A' => "f32",
                b'B' => "f64",
                b'C' => "string",
                b'E' => "method",
                b'G' => "annotation",
                b'#' => "literalarray",
                _ => "unknown",
            }
            .to_owned();
            let kind = match type_tag {
                b'C' => Some(ObjectKind::String),
                b'E' => Some(ObjectKind::Method),
                b'G' => Some(ObjectKind::Annotation),
                b'#' => Some(ObjectKind::LiteralArray),
                _ => None,
            };
            let reference = kind.map(|k| self.reference(k, raw_value)).transpose()?;
            elements.push(AnnotationElement {
                name_offset,
                name: self.string_budget(name_offset, &mut budget)?.value,
                raw_value,
                type_tag,
                type_name,
                reference,
            });
        }
        Ok(Annotation {
            range: self.range(offset, r.pos)?,
            class_index,
            annotation_type: self.field_type(offset, class_index)?,
            elements,
        })
    }
    pub fn parameter_annotations(&self, offset: u32) -> Result<ParameterAnnotations> {
        let mut budget = Budget::new();
        let mut r = self.reader(offset)?;
        let n = r.u32()?;
        let n = r.count(n, 4, "parameter annotations")?;
        budget.items::<Vec<Reference>>(n)?;
        let mut parameters = Vec::with_capacity(n);
        for _ in 0..n {
            let n = r.u32()?;
            let n = r.count(n, 4, "annotations")?;
            budget.items::<Reference>(n)?;
            let mut annotations = Vec::with_capacity(n);
            for _ in 0..n {
                annotations.push(self.reference(ObjectKind::Annotation, r.u32()?)?);
            }
            parameters.push(annotations);
        }
        Ok(ParameterAnnotations {
            range: self.range(offset, r.pos)?,
            parameters,
        })
    }
    pub fn code(&self, offset: u32) -> Result<CodeRecord> {
        let mut budget = Budget::new();
        let mut r = self.reader(offset)?;
        let num_vregs = r.uleb()?;
        let num_args = r.uleb()?;
        ensure!(
            num_vregs <= 65536 && num_args <= 65536 && num_vregs + num_args <= 65536,
            "register frame exceeds 65536 slots"
        );
        let size = r.uleb()?;
        let count = r.uleb()?;
        let code_start = r.pos as u32;
        r.skip(size as usize)?;
        let instructions = self.range(code_start, r.pos)?;
        let count = r.count(count, 3, "try blocks")?;
        budget.items::<crate::abc::TryRegion>(count)?;
        let mut tries = Vec::with_capacity(count);
        for _ in 0..count {
            let start = r.uleb()?;
            let length = r.uleb()?;
            ensure!(
                start <= size && length <= size - start,
                "try range exceeds code"
            );
            let n = r.uleb()?;
            let n = r.count(n, 3, "catch handlers")?;
            budget.items::<crate::abc::Catch>(n)?;
            let mut catches = Vec::with_capacity(n);
            for _ in 0..n {
                let type_index = r.uleb()?;
                let handler_pc = r.uleb()?;
                let code_size = r.uleb()?;
                ensure!(
                    handler_pc < size && code_size <= size - handler_pc,
                    "catch exceeds code"
                );
                catches.push(crate::abc::Catch {
                    type_index,
                    handler_pc,
                    code_size,
                });
            }
            tries.push(crate::abc::TryRegion {
                start,
                length,
                catches,
            });
        }
        Ok(CodeRecord {
            range: self.range(offset, r.pos)?,
            instructions,
            num_vregs,
            num_args,
            tries,
        })
    }
    pub fn read_range(&self, range: ByteRange) -> Result<Vec<u8>> {
        ensure!(range.start <= range.end, "reversed range");
        ensure!(
            range.len() as usize <= MAX_ALLOCATION,
            "resource_limit: raw read exceeds 64 MiB"
        );
        Ok(self
            .source
            .read(u64::from(range.start), u64::from(range.len()))?)
    }
    /// ABC Adler-32 covers version and all bytes thereafter, excluding magic/checksum.
    pub fn checksum(&self) -> Result<Checksum> {
        let header = self.header()?;
        let mut a = 1u32;
        let mut b = 0u32;
        let mut offset = 12u64;
        let mut buf = [0u8; 8192];
        while offset < self.source.len() {
            let n = (self.source.len() - offset).min(buf.as_slice().len() as u64) as usize;
            self.source.read_exact_at(offset, &mut buf[..n])?;
            for chunk in buf[..n].chunks(5552) {
                for byte in chunk {
                    a += u32::from(*byte);
                    b += a;
                }
                a %= 65521;
                b %= 65521;
            }
            offset += n as u64;
        }
        let actual = (b << 16) | a;
        Ok(Checksum {
            expected: header.fields.checksum,
            actual,
            matches: actual == header.fields.checksum,
            range: ByteRange {
                start: 12,
                end: header.fields.file_size,
            },
        })
    }
}
