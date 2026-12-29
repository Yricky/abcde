//! Lazy, checked metadata readers. Unknown literal tags are errors, never omitted values.
use crate::{
    abc::{Abc, ParseBudget},
    reader::Reader,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Literal {
    TagValue(u8),
    Bool(bool),
    Integer(i32),
    FloatBits(u32),
    Double(f64),
    String(String),
    Method {
        offset: u32,
        kind: LiteralMethodKind,
    },
    Accessor(u8),
    MethodAffiliate(u16),
    LiteralBufferIndex(u32),
    LiteralArray(u32),
    BuiltinTypeIndex(u8),
    Null(u8),
    EtsImplements(u32),
    TypedArray {
        kind: TypedArrayKind,
        offset: u32,
        count: u32,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum LiteralMethodKind {
    Method,
    Generator,
    AsyncGenerator,
    Getter,
    Setter,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TypedArrayKind {
    U1,
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    U64,
    I64,
    F32,
    F64,
    String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RequestPhase {
    Eager,
    Lazy,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ModuleRecord {
    /// ABC module literal offset. Verified CommonJS records have no
    /// module literal, use the absent offset and expose the loader proof.
    #[serde(skip_serializing_if = "absent_offset")]
    pub offset: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commonjs: Option<crate::commonjs::Origin>,
    /// Raw module literal count, retained independently from entry counts.
    pub literal_count: u32,
    /// Entries and re-exports share a checked request by table index.
    /// Equal strings at different indices retain independent request phases.
    pub module_requests: Vec<Arc<str>>,
    /// True only for a shared root. A consumer of a shared module
    /// retains ordinary initialization and must not get a directive.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// Same-ABC named requests proved during complete source recovery.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shared_requests: Vec<u32>,
    /// None for a raw module_record_at read: phases live on the owning record.
    pub request_phases: Option<Vec<RequestPhase>>,
    pub phase_table_offset: Option<u32>,
    /// Runtime slots: regular imports first, followed by namespace imports.
    pub imports: Vec<ImportEntry>,
    pub local_exports: Vec<LocalExport>,
    pub indirect_exports: Vec<IndirectExport>,
    pub star_exports: Vec<StarExport>,
}
fn absent_offset(offset: &u32) -> bool {
    *offset == u32::MAX
}

impl ModuleRecord {
    pub fn commonjs(origin: crate::commonjs::Origin) -> Self {
        Self {
            commonjs: Some(origin),
            offset: u32::MAX,
            ..Default::default()
        }
    }

    pub fn request_phase(&self, index: u32) -> Result<RequestPhase> {
        self.request_phases
            .as_ref()
            .context("unattached_module_request_phases: use Abc::module_record")?
            .get(index as usize)
            .copied()
            .context("invalid_module_request_phase_index")
    }
    pub fn has_lazy_requests(&self) -> bool {
        self.request_phases
            .as_ref()
            .is_some_and(|p| p.contains(&RequestPhase::Lazy))
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct ImportEntry {
    pub slot: u32,
    pub local_name: String,
    pub import_name: String,
    pub module_request_index: u16,
    pub module_request: Arc<str>,
    pub namespace: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct LocalExport {
    pub slot: u32,
    pub local_name: String,
    pub export_name: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct IndirectExport {
    pub export_name: String,
    pub import_name: String,
    pub module_request_index: u16,
    pub module_request: Arc<str>,
}
#[derive(Debug, Clone, Serialize)]
pub struct StarExport {
    pub module_request_index: u16,
    pub module_request: Arc<str>,
}

impl Abc {
    fn metadata_reader(&self, offset: u32) -> Result<Reader<'_>> {
        ensure!(
            offset >= 60,
            "metadata offset {offset:#x} points into ABC header"
        );
        Reader::new(&self.source, offset as usize)
    }
    fn metadata_string(&self, offset: u32, budget: &mut ParseBudget) -> Result<String> {
        let mut r = self.metadata_reader(offset)?;
        let units = (r.uleb()? >> 1) as usize;
        // Short ASCII names and paths dominate module records. Verify the
        // bytes rather than trusting the encoding hint, and charge the actual
        // retained size. Do not reserve three bytes for every ASCII code unit.
        // Keep the original checked decoder and upper bound for MUTF-8.
        if units <= 4096 && units < r.remaining() {
            let bytes = r.take(units + 1)?;
            if bytes[units] == 0 && bytes[..units].iter().all(|c| (1..=0x7f).contains(c)) {
                budget.charge(units, "metadata strings")?;
                return Ok(std::str::from_utf8(&bytes[..units])?.to_owned());
            }
        }
        budget.charge(
            units
                .checked_mul(3)
                .context("metadata string size overflow")?,
            "metadata strings",
        )?;
        self.string(offset)
    }
    fn checked_reference(&self, offset: u32) -> Result<u32> {
        ensure!(
            offset >= 60 && (offset as usize) < self.source.len() as usize,
            "invalid metadata reference {offset:#x}"
        );
        Ok(offset)
    }
    pub fn literals(&self, offset: u32) -> Result<Vec<Literal>> {
        let mut r = self.metadata_reader(offset)?;
        let raw_count = r.u32()?;
        let count = r.count(raw_count.div_ceil(2), 2, "literal")?;
        let mut budget = ParseBudget::new(self.source.len() as usize)?;
        // A typed array is one materialized value, so charge entries incrementally.
        let mut literals = Vec::new();
        for _ in 0..count {
            budget.elements::<Literal>(1, "literal records")?;
            let tag_offset = r.pos;
            let tag = r.u8()?;
            let literal = match tag {
                0x00 => Literal::TagValue(r.u8()?),
                0x01 => {
                    let value = r.u8()?;
                    ensure!(value <= 1, "invalid boolean literal {value}");
                    Literal::Bool(value != 0)
                }
                0x02 => Literal::Integer(r.u32()? as i32),
                // Preserve raw FLOAT payload: supported runtimes disagree with
                // bit-reinterpretation used by older tooling.
                0x03 => Literal::FloatBits(r.u32()?),
                0x04 => Literal::Double(f64::from_bits(r.u64()?)),
                0x05 => Literal::String(self.metadata_string(r.u32()?, &mut budget)?),
                0x06 | 0x07 | 0x16 | 0x1a | 0x1b => Literal::Method {
                    offset: self.checked_reference(r.u32()?)?,
                    kind: match tag {
                        0x06 => LiteralMethodKind::Method,
                        0x07 => LiteralMethodKind::Generator,
                        0x16 => LiteralMethodKind::AsyncGenerator,
                        0x1a => LiteralMethodKind::Getter,
                        _ => LiteralMethodKind::Setter,
                    },
                },
                0x08 => Literal::Accessor(r.u8()?),
                0x09 => Literal::MethodAffiliate(r.u16()?),
                0x0a..=0x15 => {
                    let kind = [
                        TypedArrayKind::U1,
                        TypedArrayKind::U8,
                        TypedArrayKind::I8,
                        TypedArrayKind::U16,
                        TypedArrayKind::I16,
                        TypedArrayKind::U32,
                        TypedArrayKind::I32,
                        TypedArrayKind::U64,
                        TypedArrayKind::I64,
                        TypedArrayKind::F32,
                        TypedArrayKind::F64,
                        TypedArrayKind::String,
                    ][(tag - 0x0a) as usize];
                    let offset = r.pos as u32; // Inline count+elements, not a file-offset payload.
                    let count = r.u32()?;
                    ensure!(count <= 1_000_000, "invalid typed array count {count}");
                    let width = match kind {
                        TypedArrayKind::U1 | TypedArrayKind::U8 | TypedArrayKind::I8 => 1,
                        TypedArrayKind::U16 | TypedArrayKind::I16 => 2,
                        TypedArrayKind::U64 | TypedArrayKind::I64 | TypedArrayKind::F64 => 8,
                        _ => 4,
                    };
                    r.skip(count as usize * width)?;
                    literals.push(Literal::TypedArray {
                        kind,
                        offset,
                        count,
                    });
                    return Ok(literals);
                }
                0x17 => Literal::LiteralBufferIndex(r.u32()?),
                0x18 => Literal::LiteralArray(self.checked_reference(r.u32()?)?),
                0x19 => Literal::BuiltinTypeIndex(r.u8()?),
                0x1c => Literal::EtsImplements(self.checked_reference(r.u32()?)?),
                0xff => Literal::Null(r.u8()?),
                _ => bail!("unsupported literal tag {tag:#x} at {tag_offset:#x}"),
            };
            literals.push(literal);
        }
        ensure!(
            raw_count % 2 == 0,
            "odd scalar literal value count {raw_count}"
        );
        Ok(literals)
    }
    pub(crate) fn record_field(&self, class_name: &str, name: &str) -> Result<Option<u32>> {
        let Some(class) = self.class(class_name) else {
            return Ok(None);
        };
        let mut value = None;
        for field in &class.fields {
            if self.string(field.name_offset)? == name {
                ensure!(value.is_none(), "duplicate {name} in class {class_name}");
                value = Some(
                    field
                        .value
                        .with_context(|| format!("{name} in class {class_name} has no value"))?,
                );
            }
        }
        Ok(value)
    }
    /// Scope-name metadata is not evidence of a captured binding's lexical depth.
    pub fn scope_names_offset(&self, class_name: &str) -> Result<Option<u32>> {
        self.record_field(class_name, "scopeNames")
    }
    /// Format hint only. Source recovery separately verifies the loader.
    pub fn is_commonjs(&self, class_name: &str) -> Result<bool> {
        Ok(self.record_field(class_name, "isCommonjs")? == Some(1))
    }
    pub fn module_record(&self, class_name: &str) -> Result<Option<ModuleRecord>> {
        let Some(offset) = self.record_field(class_name, "moduleRecordIdx")? else {
            return Ok(None);
        };
        let mut module = self.module_record_at(offset)?;
        let phase_offset = self
            .record_field(class_name, "moduleRequestPhaseIdx")?
            .unwrap_or(0);
        let mut budget = ParseBudget::new(self.source.len() as usize)?;
        budget.elements::<RequestPhase>(module.module_requests.len(), "module request phases")?;
        let phases = if phase_offset == 0 {
            vec![RequestPhase::Eager; module.module_requests.len()]
        } else {
            // This field points to a raw u32 count followed by one byte per
            // request, not a tagged literal array. Keep request indexes intact.
            let mut reader = self
                .metadata_reader(phase_offset)
                .context("invalid_module_request_phase_offset")?;
            let count = reader
                .u32()
                .context("truncated_module_request_phases: count")?;
            ensure!(
                count as usize == module.module_requests.len(),
                "module_request_phase_count_mismatch: {count} phases for {} requests",
                module.module_requests.len()
            );
            let count = reader
                .count(count, 1, "module request phase")
                .context("truncated_module_request_phases")?;
            let mut phases = Vec::with_capacity(count);
            for index in 0..count {
                phases.push(
                    match reader.u8().context("truncated_module_request_phases")? {
                        0 => RequestPhase::Eager,
                        1 => RequestPhase::Lazy,
                        value => bail!("unknown_module_request_phase: {value} at request {index}"),
                    },
                );
            }
            module.phase_table_offset = Some(phase_offset);
            phases
        };
        module.shared = self.record_field(class_name, "isSharedModule")? == Some(1);
        module.request_phases = Some(phases);
        Ok(Some(module))
    }
    /// The leading ampersand is part of the merged record name.
    pub(crate) fn local_request_name<'a>(&self, request: &'a str) -> Option<&'a str> {
        let record = request.strip_prefix("@normalized:N&&").unwrap_or(request);
        (record.starts_with('&') && self.class(record).is_some()).then_some(record)
    }

    pub fn has_shared_request(&self, metadata: &ModuleRecord) -> Result<bool> {
        for request in &metadata.module_requests {
            if let Some(target) = self.local_request_name(request)
                && self.record_field(target, "isSharedModule")? == Some(1)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Proves an ES module target only for references explicitly staying in this ABC.
    /// Native, CommonJS, JSON, cross-HAP and unresolved requests return false.
    pub fn is_esm_request(&self, request: &str) -> Result<bool> {
        let Some(record_name) = self.local_request_name(request) else {
            return Ok(false);
        };
        if self.record_field(record_name, "isCommonjs")? != Some(0)
            || self.record_field(record_name, "jsonFileContent")?.is_some()
        {
            return Ok(false);
        }
        let Some(offset) = self.record_field(record_name, "moduleRecordIdx")? else {
            return Ok(false);
        };
        if offset == u32::MAX {
            return Ok(false);
        }
        self.module_record_at(offset)?;
        Ok(true)
    }
    pub fn module_record_at(&self, offset: u32) -> Result<ModuleRecord> {
        let mut r = self.metadata_reader(offset)?;
        let mut budget = ParseBudget::new(self.source.len() as usize)?;
        let literal_count = r.u32()?;
        let request_count = r.u32()?;
        let count = r.count(request_count, 4, "module request")?;
        budget.elements::<Arc<str>>(count, "module requests")?;
        budget.elements::<[usize; 2]>(count, "module request reference counts")?;
        let module_requests: Vec<_> = (0..count)
            .map(|_| self.metadata_string(r.u32()?, &mut budget).map(Arc::from))
            .collect::<Result<_>>()?;
        // Shared strings avoid retaining a copy per binding. Serializers
        // and source generation may still expand each reference, so keep
        // the original four-times-input bound on those bytes separately.
        let mut expansion = ParseBudget::new(self.source.len() as usize)?;
        let mut imports = Vec::new();
        for namespace in [false, true] {
            let count = r.u32()?;
            let count = r.count(count, if namespace { 6 } else { 10 }, "module import")?;
            ensure!(
                imports.len() + count <= 1_000_000,
                "invalid combined module import count"
            );
            budget.elements::<ImportEntry>(count, "module imports")?;
            imports.reserve(count);
            for _ in 0..count {
                let local_name = self.metadata_string(r.u32()?, &mut budget)?;
                let import_name = if namespace {
                    "*".to_owned()
                } else {
                    self.metadata_string(r.u32()?, &mut budget)?
                };
                let module_request_index = r.u16()?;
                let module_request =
                    request(&module_requests, module_request_index, &mut expansion)?;
                imports.push(ImportEntry {
                    slot: imports.len() as u32,
                    local_name,
                    import_name,
                    module_request_index,
                    module_request,
                    namespace,
                });
            }
        }
        let count = r.u32()?;
        let count = r.count(count, 8, "local export")?;
        budget.elements::<LocalExport>(count, "local exports")?;
        let mut local_exports: Vec<LocalExport> = Vec::with_capacity(count);
        let mut slot = 0;
        for _ in 0..count {
            let local_name = self.metadata_string(r.u32()?, &mut budget)?;
            let export_name = self.metadata_string(r.u32()?, &mut budget)?;
            // Runtime increments only when the preceding local name changes.
            if local_exports
                .last()
                .is_some_and(|previous| previous.local_name != local_name)
            {
                slot += 1;
            }
            local_exports.push(LocalExport {
                slot,
                local_name,
                export_name,
            });
        }
        let count = r.u32()?;
        let count = r.count(count, 10, "indirect export")?;
        budget.elements::<IndirectExport>(count, "indirect exports")?;
        let mut indirect_exports = Vec::with_capacity(count);
        for _ in 0..count {
            let export_name = self.metadata_string(r.u32()?, &mut budget)?;
            let import_name = self.metadata_string(r.u32()?, &mut budget)?;
            let module_request_index = r.u16()?;
            let module_request = request(&module_requests, module_request_index, &mut expansion)?;
            indirect_exports.push(IndirectExport {
                export_name,
                import_name,
                module_request_index,
                module_request,
            });
        }
        let count = r.u32()?;
        let count = r.count(count, 2, "star export")?;
        budget.elements::<StarExport>(count, "star exports")?;
        let mut star_exports = Vec::with_capacity(count);
        for _ in 0..count {
            let module_request_index = r.u16()?;
            let module_request = request(&module_requests, module_request_index, &mut expansion)?;
            star_exports.push(StarExport {
                module_request_index,
                module_request,
            });
        }
        Ok(ModuleRecord {
            commonjs: None,
            offset,
            literal_count,
            module_requests,
            shared: false,
            shared_requests: vec![],
            request_phases: None,
            phase_table_offset: None,
            imports,
            local_exports,
            indirect_exports,
            star_exports,
        })
    }
}
fn request(requests: &[Arc<str>], index: u16, budget: &mut ParseBudget) -> Result<Arc<str>> {
    let request = requests
        .get(index as usize)
        .with_context(|| format!("invalid module request index {index}"))?;
    budget.charge(request.len(), "module request references")?;
    Ok(request.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn container(payload: &[u8]) -> Abc {
        let mut bytes = vec![0; 60];
        bytes[..8].copy_from_slice(b"PANDA\0\0\0");
        bytes[12..16].copy_from_slice(&[13, 0, 1, 0]);
        bytes.extend_from_slice(payload);
        let size = bytes.len() as u32;
        bytes[16..20].copy_from_slice(&size.to_le_bytes());
        Abc::parse(bytes).unwrap()
    }
    fn word(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    #[test]
    fn compact_metadata_charges_checked_ascii_and_keeps_mutf8_validation() {
        let abc = container(&[7, b'a', b'b', b'c', 0, 3, 0xc0, 0x80, 0, 3, b'a', 1]);
        let mut budget = ParseBudget::new(1).unwrap();
        assert_eq!(abc.metadata_string(60, &mut budget).unwrap(), "abc");
        budget.charge(1, "last byte").unwrap();
        assert!(abc.metadata_string(60, &mut budget).is_err());
        let mut budget = ParseBudget::new(20).unwrap();
        assert_eq!(abc.metadata_string(65, &mut budget).unwrap(), "\0");
        assert!(abc.metadata_string(69, &mut budget).is_err());
    }

    #[test]
    fn scalar_literals_preserve_types_bits_and_references() {
        let mut payload = Vec::new();
        word(&mut payload, 18);
        payload.extend_from_slice(&[1, 1, 2]);
        word(&mut payload, u32::MAX);
        payload.push(3);
        word(&mut payload, 1.5f32.to_bits());
        payload.push(4);
        payload.extend_from_slice(&2.5f64.to_le_bytes());
        payload.push(5);
        let string_patch = payload.len();
        word(&mut payload, 0);
        payload.push(6);
        word(&mut payload, 60);
        payload.extend_from_slice(&[9, 3, 0, 0xff, 0, 0x18]);
        word(&mut payload, 60);
        let string_offset = 60 + payload.len() as u32;
        payload[string_patch..string_patch + 4].copy_from_slice(&string_offset.to_le_bytes());
        payload.extend_from_slice(&[7, b'f', b'o', b'o', 0]);
        let abc = container(&payload);
        assert_eq!(
            abc.literals(60).unwrap(),
            vec![
                Literal::Bool(true),
                Literal::Integer(-1),
                Literal::FloatBits(1.5f32.to_bits()),
                Literal::Double(2.5),
                Literal::String("foo".into()),
                Literal::Method {
                    offset: 60,
                    kind: LiteralMethodKind::Method
                },
                Literal::MethodAffiliate(3),
                Literal::Null(0),
                Literal::LiteralArray(60)
            ]
        );
    }
    #[test]
    fn typed_arrays_retain_inline_data_offset_and_check_lengths() {
        // One type tag, a count item, then three u8 elements: odd outer count is valid.
        let mut bytes = Vec::new();
        word(&mut bytes, 5);
        bytes.push(0x0b);
        word(&mut bytes, 3);
        bytes.extend_from_slice(&[4, 5, 6]);
        assert_eq!(
            container(&bytes).literals(60).unwrap(),
            vec![Literal::TypedArray {
                kind: TypedArrayKind::U8,
                offset: 65,
                count: 3
            }]
        );
        bytes.pop();
        assert!(container(&bytes).literals(60).is_err());
        bytes[5..9].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(container(&bytes).literals(60).is_err());
    }
    #[test]
    fn rejects_unknown_truncated_odd_and_excessive_literals() {
        for bytes in [
            vec![2, 0, 0, 0, 0x7e, 0],
            vec![2, 0, 0, 0, 4, 0],
            vec![1, 0, 0, 0, 1, 0],
            vec![0xff, 0xff, 0xff, 0xff],
            vec![2, 0, 0, 0, 1, 2],
            vec![2, 0, 0, 0, 5, 0, 0, 0, 0],
        ] {
            assert!(container(&bytes).literals(60).is_err(), "{bytes:?}");
        }
        assert!(container(&[]).literals(0).is_err());
    }
    fn module_fixture() -> (Abc, u32, usize) {
        let mut payload = Vec::new();
        let mut strings = Vec::new();
        for value in ["pkg", "local", "remote", "ns", "alias", "other"] {
            strings.push(60 + payload.len() as u32);
            payload.push((value.len() as u8 * 2) | 1);
            payload.extend_from_slice(value.as_bytes());
            payload.push(0);
        }
        let offset = 60 + payload.len() as u32;
        word(&mut payload, 99); // Literal count is retained, not confused with record length.
        word(&mut payload, 1);
        word(&mut payload, strings[0]);
        word(&mut payload, 1);
        word(&mut payload, strings[1]);
        word(&mut payload, strings[2]);
        let request_index = payload.len();
        payload.extend_from_slice(&[0, 0]);
        word(&mut payload, 1);
        word(&mut payload, strings[3]);
        payload.extend_from_slice(&[0, 0]);
        word(&mut payload, 3);
        for (local, exported) in [(1, 1), (1, 4), (5, 5)] {
            word(&mut payload, strings[local]);
            word(&mut payload, strings[exported]);
        }
        word(&mut payload, 1);
        word(&mut payload, strings[4]);
        word(&mut payload, strings[2]);
        payload.extend_from_slice(&[0, 0]);
        word(&mut payload, 1);
        payload.extend_from_slice(&[0, 0]);
        payload.resize(1024, 0); // Normal string and record allocation budget.
        (container(&payload), offset, request_index + 60)
    }
    #[test]
    fn module_import_slots_and_local_export_aliases_follow_runtime_order() {
        let (abc, offset, _) = module_fixture();
        let module = abc.module_record_at(offset).unwrap();
        assert_eq!(module.literal_count, 99);
        assert_eq!(module.module_requests.as_slice(), [Arc::from("pkg")]);
        assert_eq!(module.imports[0].slot, 0);
        assert_eq!(module.imports[0].import_name, "remote");
        assert_eq!(module.imports[0].module_request.as_ref(), "pkg");
        assert_eq!(module.imports[1].slot, 1);
        assert!(module.imports[1].namespace);
        assert_eq!(module.imports[1].import_name, "*");
        assert_eq!(
            module
                .local_exports
                .iter()
                .map(|e| e.slot)
                .collect::<Vec<_>>(),
            [0, 0, 1]
        );
        assert_eq!(module.indirect_exports[0].export_name, "alias");
        assert_eq!(module.star_exports[0].module_request.as_ref(), "pkg");
        assert!(abc.module_record("missing").unwrap().is_none());
    }
    #[test]
    fn many_reexports_share_the_request_but_still_bound_serialized_expansion() {
        fn build(len: usize) -> (Abc, u32) {
            let mut bytes = Vec::new();
            let encoded = (len * 2 + 1) as u16;
            if encoded >= 128 {
                bytes.push((encoded as u8) | 128);
                bytes.push((encoded >> 7) as u8);
            } else {
                bytes.push(encoded as u8);
            }
            bytes.resize(bytes.len() + len, b'x');
            bytes.push(0);
            let name = 60 + bytes.len() as u32;
            bytes.extend([3, b'a', 0]);
            let start = 60 + bytes.len() as u32;
            for value in [0, 1, 60, 0, 0, 0, 100] {
                word(&mut bytes, value);
            }
            for _ in 0..100 {
                word(&mut bytes, name);
                word(&mut bytes, name);
                bytes.extend([0, 0]);
            }
            word(&mut bytes, 0);
            bytes.resize(1880, 0);
            (container(&bytes), start)
        }
        let (abc, start) = build(47);
        let record = abc.module_record_at(start).unwrap();
        assert_eq!(record.indirect_exports.len(), 100);
        for entry in &record.indirect_exports {
            assert!(Arc::ptr_eq(
                &record.module_requests[0],
                &entry.module_request
            ));
        }
        let entry = serde_json::to_value(&record.indirect_exports[0]).unwrap();
        assert_eq!(entry["module_request"], "x".repeat(47));
        assert_eq!(entry["module_request_index"], 0);

        let (abc, start) = build(80);
        assert!(
            abc.module_record_at(start)
                .unwrap_err()
                .to_string()
                .contains("resource_limit: module request references")
        );
    }

    #[test]
    fn malformed_module_indices_counts_and_string_expansion_are_rejected() {
        let (mut abc, offset, request_index) = module_fixture();
        let mut bytes = abc.source.read(0, abc.source.len()).unwrap();
        bytes[request_index] = 1;
        abc.source = crate::source::Source::memory(bytes.clone());
        assert!(
            abc.module_record_at(offset)
                .unwrap_err()
                .to_string()
                .contains("module request index")
        );
        bytes[offset as usize + 4..offset as usize + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        abc.source = crate::source::Source::memory(bytes);
        assert!(abc.module_record_at(offset).is_err());
        assert!(container(&[0; 8]).module_record_at(60).is_err());

        let mut payload = Vec::new();
        word(&mut payload, 0);
        word(&mut payload, 100);
        for _ in 0..100 {
            word(&mut payload, 488);
        }
        payload.extend_from_slice(&[0; 20]);
        payload.extend_from_slice(&[0x81, 0x10]); // 1024 UTF-16 units
        payload.resize(payload.len() + 1024, b'x');
        payload.push(0);
        let error = container(&payload).module_record_at(60).unwrap_err();
        assert!(error.to_string().contains("resource_limit"), "{error:#}");
    }

    #[test]
    #[ignore = "set ABC_TEST_FILE to an external ABC sample"]
    fn external_module_records_and_literals() {
        let abc =
            Abc::parse(std::fs::read(std::env::var("ABC_TEST_FILE").unwrap()).unwrap()).unwrap();
        let mut modules = 0;
        let mut imports = 0;
        let mut exports = 0;
        let mut scopes = 0;
        let mut request_shapes = std::collections::BTreeMap::new();
        let mut local_targets = 0;
        let mut proved_esm = false;
        for class in &abc.classes {
            for field in &class.fields {
                let name = abc.string(field.name_offset).unwrap();
                if name == "moduleRecordIdx" {
                    let module = abc
                        .module_record_at(field.value.unwrap())
                        .unwrap_or_else(|error| panic!("{}: {error:#}", class.name));
                    for request in &module.module_requests {
                        let (shape, target) = if request.starts_with("@normalized:N&&&") {
                            ("normalized_same_abc", Some(&request[15..]))
                        } else if request.starts_with('&') {
                            ("direct_normalized", Some(request.as_ref()))
                        } else if request.starts_with("@normalized:") {
                            ("normalized_other", None)
                        } else if request.starts_with("@ohos:") {
                            ("ohos_native", None)
                        } else {
                            ("other", None)
                        };
                        *request_shapes.entry(shape).or_insert(0usize) += 1;
                        if target.is_some_and(|name| abc.class(name).is_some()) {
                            local_targets += 1;
                        }
                        if !proved_esm {
                            proved_esm = abc.is_esm_request(request).unwrap();
                        }
                    }
                    modules += 1;
                    imports += module.imports.len();
                    exports += module.local_exports.len();
                } else if name == "scopeNames" {
                    abc.literals(field.value.unwrap())
                        .unwrap_or_else(|error| panic!("scope of {}: {error:#}", class.name));
                    scopes += 1;
                }
            }
        }
        eprintln!(
            "metadata probe: {} classes, {} methods, {modules} modules, {imports} imports, {exports} exports, {scopes} scope buffers",
            abc.classes.len(),
            abc.methods.len()
        );
        eprintln!(
            "request shapes: {request_shapes:?}; {local_targets} references to classes in this ABC; ESM target proven: {proved_esm}"
        );
        assert!(modules > 0);
    }
}
