//! Parser for the Ark dynamic ABC container and its method/code records.
use crate::{reader::Reader, source::Source};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    mem::size_of,
};

/// Container versions validated by both indexed parsing and on-demand browsing.
pub(crate) const SUPPORTED_ABC_VERSIONS: &[[u8; 4]] =
    &[[12, 0, 6, 0], [13, 0, 1, 0], [24, 0, 0, 0]];

/// Charge materialized payloads and collection elements before allocating them.
/// Four input sizes allow normal per-record Rust overhead, while repeated pointers
/// cannot multiply a small file into unbounded retained code or index tables.
/// This is an accounting limit, not an exact bound on allocator overhead.
pub(crate) struct ParseBudget {
    remaining: usize,
}
impl ParseBudget {
    pub(crate) fn new(input_size: usize) -> Result<Self> {
        Ok(Self {
            remaining: input_size.checked_mul(4).context("parse budget overflow")?,
        })
    }
    pub(crate) fn charge(&mut self, bytes: usize, label: &str) -> Result<()> {
        self.remaining = self.remaining.checked_sub(bytes).with_context(|| {
            format!("resource_limit: {label} exceeds four-times-input parse allocation budget")
        })?;
        Ok(())
    }
    pub(crate) fn elements<T>(&mut self, count: usize, label: &str) -> Result<()> {
        self.charge(
            count
                .checked_mul(size_of::<T>())
                .context("allocation size overflow")?,
            label,
        )
    }
}

#[derive(Debug, Serialize)]
pub struct Abc {
    pub version: [u8; 4],
    pub header: Header,
    pub methods: Vec<Method>,
    pub classes: Vec<Class>,
    #[serde(skip)]
    pub(crate) source: Source,
    #[serde(skip)]
    regions: Vec<Region>,
    #[serde(skip)]
    class_lookup: HashMap<String, usize>,
    #[serde(skip)]
    method_lookup: HashMap<u32, usize>,
    #[serde(skip)]
    module_entries: HashMap<String, u32>,
}
/// Raw ABC header values. Reserved fields are retained without interpreting them.
#[derive(Debug, Serialize)]
pub struct Header {
    pub checksum: u32,
    pub file_size: u32,
    pub foreign_offset: u32,
    pub foreign_size: u32,
    pub class_count: u32,
    pub class_index_offset: u32,
    pub line_number_program_count: u32,
    pub line_number_program_index_offset: u32,
    pub reserved_literal_count: u32,
    pub reserved_literal_offset: u32,
    pub region_count: u32,
    pub region_index_offset: u32,
}

#[derive(Debug, Serialize)]
struct Region {
    start: u32,
    end: u32,
    ids: Vec<u32>,
    class_ids: Vec<u32>,
}
#[derive(Debug, Serialize)]
pub struct Class {
    pub name: String,
    pub fields: Vec<Field>,
}
#[derive(Debug, Serialize)]
pub struct Field {
    pub name_offset: u32,
    /// Raw bits of INT_VALUE (signed LEB128) or VALUE (u32).
    pub value: Option<u32>,
}
#[derive(Debug, Serialize)]
pub struct Method {
    pub offset: u32,
    pub name: String,
    pub class_name: String,
    pub index_data: u32,
    pub debug_info_offset: Option<u32>,
    pub annotations: Vec<u32>,
    pub code: Option<Code>,
}
impl Method {
    pub fn function_kind(&self) -> u8 {
        ((self.index_data >> 8) & 0xff) as u8
    }
}
#[derive(Debug, Serialize)]
pub struct Code {
    pub num_vregs: u32,
    pub num_args: u32,
    pub bytes: Bytecode,
    pub tries: Vec<TryRegion>,
}
/// Method bytes are fetched only when explicitly read or decoded.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "storage", rename_all = "snake_case")]
pub enum Bytecode {
    Inline {
        bytes: Vec<u8>,
    },
    Range {
        #[serde(skip)]
        source: Source,
        offset: u64,
        length: u32,
    },
}
impl From<Vec<u8>> for Bytecode {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Inline { bytes }
    }
}
impl Bytecode {
    pub fn len(&self) -> usize {
        match self {
            Self::Inline { bytes } => bytes.len(),
            Self::Range { length, .. } => *length as usize,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn read(&self) -> Result<Vec<u8>> {
        match self {
            Self::Inline { bytes } => Ok(bytes.clone()),
            Self::Range {
                source,
                offset,
                length,
            } => Ok(source.read(*offset, u64::from(*length))?),
        }
    }
}
impl Code {
    pub fn decode(&self, isa: &crate::isa::Isa) -> Result<Vec<crate::isa::Instruction>> {
        isa.decode(&self.bytes.read()?)
    }
}

#[derive(Debug, Serialize)]
pub struct TryRegion {
    pub start: u32,
    pub length: u32,
    pub catches: Vec<Catch>,
}
#[derive(Debug, Serialize)]
pub struct Catch {
    pub type_index: u32,
    pub handler_pc: u32,
    pub code_size: u32,
}

impl Abc {
    pub fn parse(bytes: Vec<u8>) -> Result<Self> {
        Self::from_source(Source::memory(bytes))
    }
    pub fn source(&self) -> &Source {
        &self.source
    }
    pub fn from_source(source: Source) -> Result<Self> {
        let input_size = usize::try_from(source.len()).context("ABC size exceeds address space")?;
        let mut budget = ParseBudget::new(input_size)?;
        let mut r = Reader::new(&source, 0)?;
        ensure!(r.take(8)? == b"PANDA\0\0\0", "invalid ABC magic");
        let checksum = r.u32()?; // Retained; structural opening does not hash every payload.
        let version: [u8; 4] = r.take(4)?.try_into()?;
        ensure!(
            SUPPORTED_ABC_VERSIONS.contains(&version),
            "unsupported ABC version {}.{}.{}.{}; supported: 12.0.6.0, 13.0.1.0, 24.0.0.0 (bundled ISA 24.0.0.0)",
            version[0],
            version[1],
            version[2],
            version[3]
        );
        let file_size = r.u32()? as usize;
        ensure!(
            file_size == input_size && file_size >= 60,
            "ABC header file_size {file_size} differs from input size {}",
            input_size
        );
        let foreign_start = r.u32()?;
        let foreign_size = r.u32()?;
        let foreign_end = foreign_start
            .checked_add(foreign_size)
            .context("foreign range overflow")?;
        ensure!(
            foreign_end as usize <= input_size,
            "foreign range exceeds ABC size"
        );
        let num_classes = r.u32()?;
        let class_idx = r.u32()?;
        let num_lnps = r.u32()?;
        let lnp_idx = r.u32()?;
        let reserved_literals_count = r.u32()?;
        let reserved_literals_offset = r.u32()?;
        let num_regions = r.u32()?;
        let region_idx = r.u32()?;
        let class_offsets = Self::index(&source, class_idx, num_classes, &mut budget)?;
        Self::index(&source, lnp_idx, num_lnps, &mut budget)?;
        budget.elements::<u64>(class_offsets.len(), "class offset set")?;
        let mut seen_classes = HashSet::with_capacity(class_offsets.len());
        for &offset in &class_offsets {
            ensure!(
                seen_classes.insert(offset),
                "duplicate class offset {offset:#x}"
            );
        }
        let mut rr = Reader::new(&source, region_idx as usize)?;
        let count = rr.count(num_regions, 40, "index region")?;
        budget.elements::<Region>(count, "index region records")?;
        let mut regions = Vec::with_capacity(count);
        for _ in 0..count {
            let start = rr.u32()?;
            let end = rr.u32()?;
            ensure!(
                start <= end && end as usize <= input_size,
                "invalid index region {start:#x}..{end:#x}"
            );
            let class_count = rr.u32()?;
            let class_offset = rr.u32()?;
            let class_ids = Self::index(&source, class_offset, class_count, &mut budget)?;
            let ids_count = rr.u32()?;
            let ids_offset = rr.u32()?;
            let ids = Self::index(&source, ids_offset, ids_count, &mut budget)?;
            rr.take(16)?; // Reserved former field/prototype index pairs.
            regions.push(Region {
                start,
                end,
                ids,
                class_ids,
            });
        }
        budget.elements::<(String, usize, u64)>(class_offsets.len(), "class name index")?;
        let mut abc = Self {
            version,
            header: Header {
                checksum,
                file_size: file_size as u32,
                foreign_offset: foreign_start,
                foreign_size,
                class_count: num_classes,
                class_index_offset: class_idx,
                line_number_program_count: num_lnps,
                line_number_program_index_offset: lnp_idx,
                reserved_literal_count: reserved_literals_count,
                reserved_literal_offset: reserved_literals_offset,
                region_count: num_regions,
                region_index_offset: region_idx,
            },
            methods: Vec::new(),
            classes: Vec::new(),
            class_lookup: HashMap::with_capacity(class_offsets.len()),
            method_lookup: HashMap::new(),
            module_entries: HashMap::new(),
            source,
            regions,
        };
        let mut seen_methods = HashSet::new();
        for offset in class_offsets {
            ensure!(
                offset >= 60 && (offset as usize) < abc.source.len() as usize,
                "invalid class offset {offset:#x}"
            );
            if offset >= foreign_start && offset < foreign_end {
                continue;
            }
            let (class, methods) = abc
                .parse_class(offset, &mut budget, &mut seen_methods)
                .with_context(|| format!("class at {offset:#x}"))?;
            ensure!(
                abc.methods.len() + methods.len() <= 1_000_000,
                "ABC exceeds 1,000,000 methods"
            );
            budget.charge(class.name.len(), "class name index keys")?;
            ensure!(
                abc.class_lookup
                    .insert(class.name.clone(), abc.classes.len())
                    .is_none(),
                "duplicate class name {}",
                class.name
            );
            abc.classes.push(class);
            abc.methods.extend(methods);
        }
        budget.elements::<(u32, usize, u64)>(abc.methods.len(), "method index")?;
        abc.method_lookup = abc
            .methods
            .iter()
            .enumerate()
            .map(|(i, m)| (m.offset, i))
            .collect();
        for method in abc.methods.iter().filter(|m| m.name == "func_main_0") {
            budget.charge(
                method.class_name.len() + size_of::<(String, u32, u64)>(),
                "module entry index",
            )?;
            abc.module_entries
                .entry(method.class_name.clone())
                .and_modify(|offset| *offset = u32::MAX)
                .or_insert(method.offset);
        }
        Ok(abc)
    }
    fn index(
        source: &Source,
        offset: u32,
        count: u32,
        budget: &mut ParseBudget,
    ) -> Result<Vec<u32>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut r = Reader::new(source, offset as usize)?;
        let count = r.count(count, 4, "index")?;
        budget.elements::<u32>(count, "index table")?;
        (0..count).map(|_| r.u32()).collect()
    }
    fn annotation(&self, offset: u32) -> Result<(String, Reader<'_>)> {
        let region = self
            .regions
            .iter()
            .find(|r| r.start <= offset && offset < r.end)
            .context("annotation outside index regions")?;
        let mut reader = Reader::new(&self.source, offset as usize)?;
        let index = reader.u16()? as usize;
        let class = *region
            .class_ids
            .get(index)
            .context("annotation class index out of bounds")?;
        Ok((self.string(class)?, reader))
    }

    /// Missing call-type annotation means all three implicit arguments are present.
    /// Explicit alternative calling conventions are not lowered yet.
    pub fn check_default_call_type(&self, method: &Method) -> Result<()> {
        for &offset in &method.annotations {
            ensure!(
                self.annotation(offset)?.0 != "L_ESCallTypeAnnotation;",
                "unsupported_call_type: explicit ESCallType annotation"
            );
        }
        Ok(())
    }

    /// MethodLiteral::GetConcurrentRequestedModules uses a set. Absence
    /// of the annotation is distinct from an explicitly empty set.
    pub fn concurrent_requests(
        &self,
        method: &Method,
    ) -> Result<Option<std::collections::BTreeSet<u32>>> {
        let mut requests = None;
        for &offset in &method.annotations {
            let (name, mut reader) = self.annotation(offset)?;
            if name != "L_ESConcurrentModuleRequestsAnnotation;" {
                continue;
            }
            ensure!(
                requests.is_none(),
                "duplicate concurrent request annotation"
            );
            let mut indices = std::collections::BTreeSet::new();
            let count = u32::from(reader.u16()?);
            let n = reader.count(count, 9, "concurrent module request")?;
            // AnnotationDataAccessor stores u32 name/value pairs, followed
            // by their scalar tags. '7' denotes a U32.
            let mut names = HashSet::new();
            for _ in 0..n {
                let key = reader.u32()?;
                if names.insert(key) {
                    ensure!(
                        self.string(key)? == "ConcurrentModuleRequest",
                        "unexpected concurrent request key"
                    );
                }
                indices.insert(reader.u32()?);
            }
            ensure!(
                reader.take(n)?.iter().all(|&tag| tag == b'7'),
                "invalid concurrent request type"
            );
            requests = Some(indices);
        }
        Ok(requests)
    }

    pub fn module_entry(&self, record: &str) -> Result<&Method> {
        let &offset = self
            .module_entries
            .get(record)
            .context("missing_module_initializer: func_main_0 not found")?;
        ensure!(
            offset != u32::MAX,
            "ambiguous_module_initializer: multiple func_main_0 methods"
        );
        self.method(offset)
            .context("invalid module initializer index")
    }
    pub fn method(&self, offset: u32) -> Option<&Method> {
        self.method_lookup
            .get(&offset)
            .and_then(|&i| self.methods.get(i))
            .filter(|m| m.offset == offset)
    }
    pub(crate) fn class(&self, name: &str) -> Option<&Class> {
        self.class_lookup
            .get(name)
            .map(|&index| &self.classes[index])
    }
    pub fn string(&self, offset: u32) -> Result<String> {
        ensure!(
            offset >= 60,
            "string offset {offset:#x} points into ABC header"
        );
        Reader::new(&self.source, offset as usize)?.string()
    }
    pub fn resolve_id(&self, method: &Method, index: u32) -> Result<u32> {
        let region = self
            .regions
            .iter()
            .find(|r| method.offset >= r.start && method.offset < r.end)
            .with_context(|| format!("no index region for method {:#x}", method.offset))?;
        region
            .ids
            .get(index as usize)
            .copied()
            .with_context(|| format!("invalid MSL index {index} in method {}", method.name))
    }
    fn parse_class(
        &self,
        offset: u32,
        budget: &mut ParseBudget,
        seen_methods: &mut HashSet<u32>,
    ) -> Result<(Class, Vec<Method>)> {
        let mut descriptor_reader = Reader::new(&self.source, offset as usize)?;
        let descriptor_units = (descriptor_reader.uleb()? >> 1) as usize;
        budget.charge(
            descriptor_units
                .checked_mul(3)
                .context("class descriptor size overflow")?,
            "class descriptor",
        )?;
        let mut r = Reader::new(&self.source, offset as usize)?;
        let descriptor = r.string()?;
        let name = descriptor.strip_prefix('L').unwrap_or(&descriptor);
        let name = name.strip_suffix(';').unwrap_or(name);
        budget.charge(name.len(), "class name")?;
        let class_name = name.to_owned();
        r.u32()?; // superclass
        r.uleb()?; // flags
        let num_fields = r.uleb()?;
        let num_methods = r.uleb()?;
        loop {
            match r.u8()? {
                0 => break,
                1 => {
                    let n = r.uleb()?;
                    let n = r.count(n, 2, "interface")?;
                    r.take(n * 2)?;
                }
                2 => {
                    r.u8()?;
                }
                3..=7 => {
                    r.u32()?;
                }
                tag => bail!("unknown class tag {tag:#x}"),
            }
        }
        let fields = r.count(num_fields, 10, "field")?;
        budget.elements::<Class>(1, "class records")?;
        budget.elements::<Field>(fields, "field records")?;
        let mut class_fields = Vec::with_capacity(fields);
        for _ in 0..fields {
            r.take(4)?;
            let name_offset = r.u32()?;
            let mut value = None;
            r.uleb()?;
            loop {
                match r.u8()? {
                    0 => break,
                    1 => {
                        ensure!(value.is_none(), "duplicate field value");
                        value = Some(r.sleb()? as u32);
                    }
                    2 => {
                        ensure!(value.is_none(), "duplicate field value");
                        value = Some(r.u32()?);
                    }
                    3..=6 => {
                        r.u32()?;
                    }
                    tag => bail!("unknown field tag {tag:#x}"),
                }
            }
            class_fields.push(Field { name_offset, value });
        }
        let count = r.count(num_methods, 10, "method")?;
        budget.elements::<Method>(count, "method records")?;
        let mut methods = Vec::with_capacity(count);
        for _ in 0..count {
            let offset = r.pos as u32;
            budget.elements::<u64>(1, "method offset set")?;
            ensure!(
                seen_methods.insert(offset),
                "duplicate method offset {offset:#x}"
            );
            r.u16()?; // declaring class index
            r.u16()?; // reserved prototype index
            let name_offset = r.u32()?;
            // At most three UTF-8 bytes per UTF-16 code unit. Charge before
            // string decoding, including when many methods share one name.
            let mut name_reader = Reader::new(&self.source, name_offset as usize)?;
            let name_units = (name_reader.uleb()? >> 1) as usize;
            budget.charge(
                name_units
                    .checked_mul(3)
                    .context("method name size overflow")?,
                "method name",
            )?;
            let name = self.string(name_offset)?;
            let index_data = r.uleb()?;
            let mut debug_info_offset = None;
            let mut annotations = Vec::new();
            let mut code = None;
            loop {
                match r.u8()? {
                    0 => break,
                    1 => {
                        ensure!(code.is_none(), "duplicate code tag in method {name}");
                        let offset = r.u32()?;
                        code = Some(
                            self.parse_code(offset, budget)
                                .with_context(|| format!("code of {name} at {offset:#x}"))?,
                        );
                    }
                    2 => {
                        r.u8()?;
                    }
                    5 => {
                        ensure!(
                            debug_info_offset.is_none(),
                            "duplicate debug info tag in method {name}"
                        );
                        debug_info_offset = Some(r.u32()?);
                    }
                    6 => {
                        budget.elements::<u32>(1, "method annotation offsets")?;
                        annotations.push(r.u32()?);
                    }
                    3..=4 | 7..=9 => {
                        r.u32()?;
                    }
                    tag => bail!("unknown method tag {tag:#x} in {name}"),
                }
            }
            budget.charge(class_name.len(), "method class name")?;
            methods.push(Method {
                offset,
                name,
                class_name: class_name.clone(),
                index_data,
                debug_info_offset,
                annotations,
                code,
            });
        }
        Ok((
            Class {
                name: class_name,
                fields: class_fields,
            },
            methods,
        ))
    }
    fn parse_code(&self, offset: u32, budget: &mut ParseBudget) -> Result<Code> {
        ensure!(offset >= 60, "code offset points into ABC header");
        let mut r = Reader::new(&self.source, offset as usize)?;
        let num_vregs = r.uleb()?;
        let num_args = r.uleb()?;
        ensure!(
            num_vregs <= 65536 && num_args <= 65536 && num_vregs + num_args <= 65536,
            "register frame exceeds 65536 slots"
        );
        let code_size = r.uleb()?;
        let tries_count = r.uleb()?;
        let bytes = Bytecode::Range {
            source: self.source.clone(),
            offset: r.pos as u64,
            length: code_size,
        };
        r.skip(code_size as usize)?;
        let count = r.count(tries_count, 3, "try region")?;
        budget.elements::<TryRegion>(count, "try region records")?;
        let mut tries = Vec::with_capacity(count);
        for _ in 0..count {
            let start = r.uleb()?;
            let length = r.uleb()?;
            ensure!(
                start <= code_size && length <= code_size - start,
                "try range exceeds code size"
            );
            let n = r.uleb()?;
            let n = r.count(n, 3, "catch handler")?;
            budget.elements::<Catch>(n, "catch handler records")?;
            let mut catches = Vec::with_capacity(n);
            for _ in 0..n {
                let type_index = r.uleb()?;
                let handler_pc = r.uleb()?;
                let size = r.uleb()?;
                ensure!(
                    handler_pc < code_size && size <= code_size - handler_pc,
                    "catch handler exceeds code size"
                );
                catches.push(Catch {
                    type_index,
                    handler_pc,
                    code_size: size,
                });
            }
            tries.push(TryRegion {
                start,
                length,
                catches,
            });
        }
        Ok(Code {
            num_vregs,
            num_args,
            bytes,
            tries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn empty_abc() -> Vec<u8> {
        let mut bytes = vec![0; 60];
        bytes[..8].copy_from_slice(b"PANDA\0\0\0");
        bytes[12..16].copy_from_slice(&[12, 0, 6, 0]);
        bytes[16..20].copy_from_slice(&60u32.to_le_bytes());
        bytes
    }
    #[test]
    fn parses_empty_container() {
        assert!(Abc::parse(empty_abc()).unwrap().methods.is_empty());
    }
    #[test]
    fn parses_method_code_try_table_and_region_ids() {
        let mut bytes = empty_abc();
        bytes.resize(108, 0); // region header, class index, one MSL entry
        let class_offset = bytes.len() as u32;
        bytes.extend_from_slice(&[7, b'L', b'C', b';', 0]);
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[0, 1, 1, 2, 0, 0]); // flags, field/method counts, source language, end tags
        bytes.extend_from_slice(&[0; 8]); // field class/type/name
        bytes.extend_from_slice(&[0, 1, 123, 0]); // flags, integer value, end
        let method_offset = bytes.len() as u32;
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&[0x80, 0x8a, 0x14, 1]); // region 5, function kind 5, code tag
        let code_pointer = bytes.len();
        bytes.extend_from_slice(&[0; 4]);
        bytes.push(5); // DEBUG_INFO
        let debug_pointer = bytes.len();
        bytes.extend_from_slice(&[0; 4]);
        bytes.push(0);
        let code_offset = bytes.len() as u32;
        // One register, three implicit arguments, returnundefined, one catch-all.
        bytes.extend_from_slice(&[1, 3, 1, 1, 101, 0, 1, 1, 0, 0, 1]);
        let name_offset = bytes.len() as u32;
        bytes.extend_from_slice(&[3, b'f', 0]);
        let file_size = bytes.len() as u32;
        for (at, value) in [
            (16, file_size),
            (28, 1),
            (32, 100),
            (52, 1),
            (56, 60),
            (60, class_offset),
            (64, file_size),
            (76, 1),
            (80, 104),
            (100, class_offset),
            (104, name_offset),
            (method_offset as usize + 4, name_offset),
            (code_pointer, code_offset),
            (debug_pointer, name_offset),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        // Removed table fields use arbitrary sentinel values in real ABCs.
        bytes[44..52].fill(0xff);
        bytes[84..100].fill(0xff);
        let abc = Abc::parse(bytes).unwrap();
        let method = &abc.methods[0];
        assert_eq!(method.name, "f");
        assert_eq!(method.class_name, "C");
        assert_eq!(method.offset, method_offset);
        assert_eq!(method.index_data, (5 << 16) | (5 << 8));
        assert_eq!(method.function_kind(), 5);
        assert_eq!(method.debug_info_offset, Some(name_offset));
        assert_eq!(abc.resolve_id(method, 0).unwrap(), name_offset);
        assert!(abc.resolve_id(method, 1).is_err());
        let code = method.code.as_ref().unwrap();
        assert_eq!(code.bytes.read().unwrap(), [101]);
        assert_eq!(code.num_args, 3);
        assert_eq!(code.tries[0].catches[0].handler_pc, 0);
    }
    #[test]
    fn retains_record_fields_for_lazy_module_and_scope_readers() {
        let mut bytes = empty_abc();
        bytes.resize(64, 0);
        let descriptor = "L&pkg/path&1;";
        uleb(&mut bytes, (descriptor.len() as u32 * 2) | 1);
        bytes.extend_from_slice(descriptor.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[0, 3, 0, 0]); // flags, fields, methods, end
        let mut fields = Vec::new();
        for _ in 0..3 {
            fields.push(bytes.len());
            bytes.extend_from_slice(&[0; 8]);
            bytes.extend_from_slice(&[0, 2]); // flags, VALUE
            bytes.extend_from_slice(&[0; 4]);
            bytes.push(0);
        }
        for (field, name) in fields
            .iter()
            .zip(["moduleRecordIdx", "scopeNames", "isCommonjs"])
        {
            let offset = bytes.len() as u32;
            uleb(&mut bytes, (name.len() as u32 * 2) | 1);
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(0);
            patch(&mut bytes, field + 4, offset);
        }
        let module_offset = bytes.len() as u32;
        bytes.extend_from_slice(&[0; 28]); // literal count, requests, five entry counts
        let scope_offset = bytes.len() as u32;
        bytes.extend_from_slice(&[0; 4]); // empty literal buffer
        patch(&mut bytes, fields[0] + 10, module_offset);
        patch(&mut bytes, fields[1] + 10, scope_offset);
        let size = bytes.len() as u32;
        for (offset, value) in [(16, size), (28, 1), (32, 60), (60, 64)] {
            patch(&mut bytes, offset, value);
        }
        let mut abc = Abc::parse(bytes).unwrap();
        assert_eq!(abc.classes[0].fields[0].value, Some(module_offset));
        assert_eq!(
            abc.module_record("&pkg/path&1").unwrap().unwrap().offset,
            module_offset
        );
        assert_eq!(
            abc.scope_names_offset("&pkg/path&1").unwrap(),
            Some(scope_offset)
        );
        assert!(abc.literals(scope_offset).unwrap().is_empty());
        assert!(abc.is_esm_request("&pkg/path&1").unwrap());
        assert!(abc.is_esm_request("@normalized:N&&&pkg/path&1").unwrap());
        for request in [
            "@ohos:native",
            "@normalized:N&other&&pkg/path&1",
            "&missing&",
        ] {
            assert!(!abc.is_esm_request(request).unwrap());
        }
        abc.classes[0].fields[2].value = Some(1);
        assert!(!abc.is_esm_request("&pkg/path&1").unwrap());
    }
    #[test]
    fn rejects_invalid_headers_and_counts() {
        assert!(Abc::parse(vec![]).is_err());
        let mut bytes = empty_abc();
        bytes[12] = 99;
        assert!(
            Abc::parse(bytes)
                .unwrap_err()
                .to_string()
                .contains("unsupported ABC version")
        );
        let mut bytes = empty_abc();
        bytes[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Abc::parse(bytes).is_err());
        let mut bytes = empty_abc();
        bytes[16] = 61;
        assert!(Abc::parse(bytes).is_err());
    }

    fn patch(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn uleb(bytes: &mut Vec<u8>, mut value: u32) {
        loop {
            let byte = (value & 127) as u8;
            value >>= 7;
            bytes.push(byte | if value != 0 { 128 } else { 0 });
            if value == 0 {
                break;
            }
        }
    }

    fn annotation_fixture(annotation_class: &str, class_index: u16) -> Vec<u8> {
        let mut bytes = empty_abc();
        bytes.resize(108, 0);
        let class = bytes.len() as u32;
        bytes.extend_from_slice(&[7, b'L', b'C', b';', 0]);
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(&[0, 0, 1, 0]);
        let method = bytes.len();
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&[0x80, 2, 1]); // normal function and code tag
        let code_patch = bytes.len();
        bytes.extend_from_slice(&[0; 4]);
        bytes.push(6); // ANNOTATION
        let annotation_patch = bytes.len();
        bytes.extend_from_slice(&[0; 4]);
        bytes.push(0);
        let code = bytes.len() as u32;
        bytes.extend_from_slice(&[0, 3, 1, 0, 101]);
        let name = bytes.len() as u32;
        bytes.extend_from_slice(&[3, b'f', 0]);
        let annotation_name = bytes.len() as u32;
        uleb(&mut bytes, ((annotation_class.len() as u32) << 1) | 1);
        bytes.extend_from_slice(annotation_class.as_bytes());
        bytes.push(0);
        let annotation = bytes.len() as u32;
        bytes.extend_from_slice(&class_index.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.resize(bytes.len() + 128, 0);
        let size = bytes.len() as u32;
        for (at, value) in [
            (16, size),
            (28, 1),
            (32, 100),
            (52, 1),
            (56, 60),
            (60, class),
            (64, size),
            (68, 1),
            (72, 104),
            (100, class),
            (104, annotation_name),
            (method + 4, name),
            (code_patch, code),
            (annotation_patch, annotation),
        ] {
            patch(&mut bytes, at, value);
        }
        bytes
    }

    #[test]
    fn method_annotations_gate_implicit_argument_layout() {
        let abc = Abc::parse(annotation_fixture("L_ESSlotNumberAnnotation;", 0)).unwrap();
        assert_eq!(abc.methods[0].annotations.len(), 1);
        abc.check_default_call_type(&abc.methods[0]).unwrap();
        let abc = Abc::parse(annotation_fixture("L_ESCallTypeAnnotation;", 0)).unwrap();
        assert!(
            abc.check_default_call_type(&abc.methods[0])
                .unwrap_err()
                .to_string()
                .contains("unsupported_call_type")
        );
        let abc = Abc::parse(annotation_fixture("L_ESSlotNumberAnnotation;", 1)).unwrap();
        assert!(
            abc.check_default_call_type(&abc.methods[0])
                .unwrap_err()
                .to_string()
                .contains("out of bounds")
        );
    }

    fn repeated_code_fixture(method_count: u32, shared: bool) -> Vec<u8> {
        let mut bytes = empty_abc();
        bytes.resize(64, 0);
        bytes.extend_from_slice(&[7, b'L', b'C', b';', 0]);
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[0, 0]); // flags and fields
        uleb(&mut bytes, method_count);
        bytes.push(0); // class tags end
        let mut methods = Vec::new();
        for _ in 0..method_count {
            methods.push(bytes.len());
            bytes.extend_from_slice(&[0; 8]);
            bytes.extend_from_slice(&[0, 1]); // index data and code tag
            bytes.extend_from_slice(&[0; 4]);
            bytes.push(0);
        }
        let mut code_offsets = Vec::new();
        for _ in 0..if shared { 1 } else { method_count } {
            code_offsets.push(bytes.len() as u32);
            bytes.extend_from_slice(&[0, 3]);
            uleb(&mut bytes, 4096);
            bytes.push(0); // no try regions
            bytes.resize(bytes.len() + 4096, 101);
        }
        let name = bytes.len() as u32;
        bytes.extend_from_slice(&[3, b'f', 0]);
        for (index, &method) in methods.iter().enumerate() {
            patch(&mut bytes, method + 4, name);
            patch(
                &mut bytes,
                method + 10,
                code_offsets[if shared { 0 } else { index }],
            );
        }
        let size = bytes.len() as u32;
        patch(&mut bytes, 16, size);
        patch(&mut bytes, 28, 1);
        patch(&mut bytes, 32, 60);
        patch(&mut bytes, 60, 64);
        bytes
    }

    #[test]
    fn rejects_duplicate_classes_and_methods() {
        let mut bytes = repeated_code_fixture(1, true);
        let index = bytes.len() as u32;
        bytes.extend_from_slice(&64u32.to_le_bytes());
        bytes.extend_from_slice(&64u32.to_le_bytes());
        let size = bytes.len() as u32;
        patch(&mut bytes, 16, size);
        patch(&mut bytes, 28, 2);
        patch(&mut bytes, 32, index);
        assert!(
            Abc::parse(bytes)
                .unwrap_err()
                .to_string()
                .contains("duplicate class offset")
        );

        // A repeated method can also be reached through overlapping class records.
        // Check the shared method-offset guard separately from class-index deduplication.
        let abc = Abc::parse(repeated_code_fixture(1, true)).unwrap();
        let mut budget = ParseBudget::new(abc.source.len() as usize).unwrap();
        let mut seen = HashSet::new();
        abc.parse_class(64, &mut budget, &mut seen).unwrap();
        assert!(
            abc.parse_class(64, &mut budget, &mut seen)
                .unwrap_err()
                .to_string()
                .contains("duplicate method offset")
        );
    }

    #[test]
    fn duplicate_class_names_are_rejected() {
        let mut bytes = empty_abc();
        bytes.resize(68, 0);
        let mut offsets = Vec::new();
        for _ in 0..2 {
            offsets.push(bytes.len() as u32);
            bytes.extend_from_slice(&[7, b'L', b'C', b';', 0]);
            bytes.extend_from_slice(&[0; 8]); // superclass, flags, counts, end
        }
        let size = bytes.len() as u32;
        for (offset, value) in [
            (16, size),
            (28, 2),
            (32, 60),
            (60, offsets[0]),
            (64, offsets[1]),
        ] {
            patch(&mut bytes, offset, value);
        }
        let error = Abc::parse(bytes).unwrap_err();
        assert!(
            error.to_string().contains("duplicate class name"),
            "{error:#}"
        );
    }

    #[test]
    fn shared_and_distinct_code_are_both_range_backed() {
        // Shared payloads are references, so they no longer consume duplicate code allocations.
        assert_eq!(
            Abc::parse(repeated_code_fixture(8, true))
                .unwrap()
                .methods
                .len(),
            8
        );
        assert_eq!(
            Abc::parse(repeated_code_fixture(8, false))
                .unwrap()
                .methods
                .len(),
            8
        );
    }

    #[test]
    fn opening_retains_ranges_instead_of_materializing_method_payloads() {
        use crate::source::{ByteSource, ReadError};
        use std::{cell::RefCell, rc::Rc};
        struct Counted {
            bytes: Vec<u8>,
            reads: Rc<RefCell<Vec<(u64, usize)>>>,
        }
        impl ByteSource for Counted {
            fn len(&self) -> u64 {
                self.bytes.len() as u64
            }
            fn read_exact_at(
                &self,
                offset: u64,
                output: &mut [u8],
            ) -> std::result::Result<(), ReadError> {
                self.reads.borrow_mut().push((offset, output.len()));
                self.bytes.read_exact_at(offset, output)
            }
        }
        let bytes = repeated_code_fixture(8, false);
        let total = bytes.len();
        let reads = Rc::new(RefCell::new(Vec::new()));
        let abc = Abc::from_source(Source::new(Counted {
            bytes,
            reads: reads.clone(),
        }))
        .unwrap();
        let opening = reads.borrow().clone();
        assert!(opening.iter().all(|(_, length)| *length <= 512));
        assert!(opening.iter().map(|(_, length)| length).sum::<usize>() < total / 2);
        for method in &abc.methods {
            let Bytecode::Range { offset, length, .. } = &method.code.as_ref().unwrap().bytes
            else {
                panic!("eager method payload")
            };
            assert_eq!(*length, 4096);
            // Metadata prefetch may touch a prefix, but no cursor visits the body interior.
            let middle = offset + u64::from(*length) / 2;
            assert!(
                opening
                    .iter()
                    .all(|(at, n)| !(*at <= middle && middle < *at + *n as u64))
            );
        }
        reads.borrow_mut().clear();
        assert_eq!(
            abc.methods[3].code.as_ref().unwrap().bytes.read().unwrap(),
            vec![101; 4096]
        );
        assert_eq!(reads.borrow().len(), 1);
        assert_eq!(reads.borrow()[0].1, 4096);
    }

    #[test]
    fn repeated_region_index_tables_are_bounded() {
        let mut bytes = empty_abc();
        bytes.resize(60 + 8 * 40 + 100 * 4, 0);
        let size = bytes.len() as u32;
        patch(&mut bytes, 16, size);
        patch(&mut bytes, 52, 8);
        patch(&mut bytes, 56, 60);
        for index in 0..8 {
            let region = 60 + index * 40;
            patch(&mut bytes, region + 4, size);
            patch(&mut bytes, region + 16, 100);
            patch(&mut bytes, region + 20, 60 + 8 * 40);
        }
        assert!(
            Abc::parse(bytes)
                .unwrap_err()
                .to_string()
                .contains("resource_limit: index table")
        );
    }

    #[test]
    fn signed_field_values_accept_i32_extremes_and_reject_overflow() {
        let fixture = |value: &[u8]| {
            let mut bytes = empty_abc();
            bytes.resize(64, 0);
            bytes.extend_from_slice(&[7, b'L', b'C', b';', 0]);
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&[0, 1, 0, 0]); // flags, one field, no methods, end
            bytes.extend_from_slice(&[0; 8]);
            bytes.extend_from_slice(&[0, 1]); // field flags and signed INT_VALUE tag
            bytes.extend_from_slice(value);
            bytes.push(0);
            let size = bytes.len() as u32;
            patch(&mut bytes, 16, size);
            patch(&mut bytes, 28, 1);
            patch(&mut bytes, 32, 60);
            patch(&mut bytes, 60, 64);
            bytes
        };
        for value in [
            &[0x7f][..],
            &[0x80, 0x80, 0x80, 0x80, 0x78],
            &[0xff, 0xff, 0xff, 0xff, 0x07],
        ] {
            assert!(Abc::parse(fixture(value)).is_ok(), "{value:x?}");
        }
        for value in [
            &[0x80, 0x80, 0x80, 0x80, 0x08][..],
            &[0x80, 0x80, 0x80, 0x80, 0x77],
        ] {
            let error = Abc::parse(fixture(value)).unwrap_err();
            assert!(format!("{error:#}").contains("signed field LEB128 overflow"));
        }
    }
}

#[cfg(test)]
mod real_file_tests {
    use super::*;
    #[test]
    #[ignore = "set ABC_TEST_FILE to an external ABC sample"]
    fn parses_and_decodes_external_abc() {
        let path = std::env::var("ABC_TEST_FILE").expect("ABC_TEST_FILE is required");
        let abc = Abc::parse(std::fs::read(path).unwrap()).unwrap();
        let isa = crate::isa::Isa::load().unwrap();
        let mut instruction_count = 0;
        let mut code_count = 0;
        for method in &abc.methods {
            if let Some(code) = &method.code {
                let decoded = code.decode(&isa).unwrap_or_else(|e| {
                    panic!(
                        "{}::{} @ {:#x}: {e:#}",
                        method.class_name, method.name, method.offset
                    )
                });
                instruction_count += decoded.len();
                code_count += 1;
            }
        }
        eprintln!(
            "version {:?}; methods {}; code {}; instructions {}",
            abc.version,
            abc.methods.len(),
            code_count,
            instruction_count
        );
        assert!(instruction_count > 0);
    }
}
