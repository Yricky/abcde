use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct LiteralRecord {
    pub range: ByteRange,
    pub tag: u8,
    pub value: LiteralValue,
}
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiteralValue {
    Byte {
        value: u8,
    },
    Integer {
        value: i32,
    },
    Float {
        bits: u32,
    },
    Double {
        bits: u64,
    },
    Affiliate {
        value: u16,
    },
    BufferIndex {
        value: u32,
    },
    Reference {
        reference: Reference,
    },
    /// Retain the existing engine's extension without inventing a target type.
    EtsImplements {
        offset: u32,
    },
    /// Typed-array data is inline in the supported dynamic ABC layouts. Retain
    /// its count/range and decode selected elements on demand.
    TypedArray {
        count: u32,
        elements: ByteRange,
        width: u8,
    },
}
#[derive(Debug, Clone, Serialize)]
pub struct LiteralArray {
    pub range: ByteRange,
    pub raw_count: u32,
    pub values: Vec<LiteralRecord>,
}
#[derive(Debug, Clone, Serialize)]
pub struct TypedArrayValue {
    pub index: u32,
    pub raw_bits: u64,
    pub string: Option<StringRecord>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ModuleEntry {
    pub range: ByteRange,
    pub kind: ModuleEntryKind,
    pub slot: Option<u32>,
    pub local_name_offset: Option<u32>,
    pub import_name_offset: Option<u32>,
    pub export_name_offset: Option<u32>,
    pub local_name: Option<String>,
    pub import_name: Option<String>,
    pub export_name: Option<String>,
    pub module_request_index: Option<u16>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleEntryKind {
    RegularImport,
    NamespaceImport,
    LocalExport,
    IndirectExport,
    StarExport,
}
#[derive(Debug, Clone, Serialize)]
pub struct ModuleRecord {
    pub range: ByteRange,
    pub literal_count: u32,
    pub module_request_offsets: Vec<u32>,
    pub module_requests: Vec<String>,
    pub entries: Vec<ModuleEntry>,
}
impl ModuleRecord {
    pub fn export_name(&self) -> Option<&str> {
        let exports = self
            .entries
            .iter()
            .filter(|e| e.kind == ModuleEntryKind::LocalExport)
            .collect::<Vec<_>>();
        if exports.len() == 1
            && !self
                .entries
                .iter()
                .any(|e| e.kind == ModuleEntryKind::IndirectExport)
        {
            exports[0].export_name.as_deref()
        } else {
            None
        }
    }
    pub fn external_import(&self, slot: u32) -> Option<&ModuleEntry> {
        self.entries.iter().find(|e| {
            matches!(
                e.kind,
                ModuleEntryKind::RegularImport | ModuleEntryKind::NamespaceImport
            ) && e.slot == Some(slot)
        })
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct OhmUrl {
    pub raw: String,
    pub prefix: Option<&'static str>,
    pub body: String,
    pub is_abc_module: bool,
    pub is_system_module: bool,
    pub is_native_module: bool,
    pub is_normalized: bool,
    /// Raw normalized '&' components; no guessed cross-HAP resolution.
    pub normalized_parts: Vec<String>,
}
impl OhmUrl {
    pub fn parse(value: &str) -> Self {
        let prefix = [
            "@bundle:",
            "@package:",
            "@app:",
            "@native:",
            "@ohos:",
            "@hms:",
            "@normalized:",
        ]
        .into_iter()
        .find(|p| value.starts_with(p));
        let body = value
            .strip_prefix(prefix.unwrap_or(""))
            .unwrap_or(value)
            .to_owned();
        let is_normalized = prefix == Some("@normalized:");
        Self {
            raw: value.to_owned(),
            prefix,
            normalized_parts: if is_normalized {
                body.split('&').map(str::to_owned).collect()
            } else {
                Vec::new()
            },
            body,
            is_abc_module: value.starts_with("@bundle:")
                || value.starts_with("@package:")
                || value.starts_with("@normalized:N&&&"),
            is_system_module: value.starts_with("@ohos:"),
            is_native_module: value.starts_with("@app:") || value.starts_with("@normalized:Y"),
            is_normalized,
        }
    }
}
impl AbcBrowser {
    pub fn literal_array(&self, offset: u32) -> Result<LiteralArray> {
        let mut r = self.reader(offset)?;
        let raw_count = r.u32()?;
        let n = r.count(raw_count.div_ceil(2), 2, "literals")?;
        let mut budget = Budget::new();
        let mut values = Vec::new();
        for _ in 0..n {
            budget.items::<LiteralRecord>(1)?;
            let start = r.pos as u32;
            let tag = r.u8()?;
            let value = match tag {
                0 | 1 | 8 | 0x19 | 0xff => {
                    let value = r.u8()?;
                    if tag == 1 {
                        ensure!(value <= 1, "invalid boolean literal");
                    }
                    LiteralValue::Byte { value }
                }
                2 => LiteralValue::Integer {
                    value: r.u32()? as i32,
                },
                3 => LiteralValue::Float { bits: r.u32()? },
                4 => LiteralValue::Double { bits: r.u64()? },
                5 | 6 | 7 | 0x16 | 0x18 | 0x1a | 0x1b => {
                    let kind = match tag {
                        5 => ObjectKind::String,
                        0x18 => ObjectKind::LiteralArray,
                        _ => ObjectKind::Method,
                    };
                    LiteralValue::Reference {
                        reference: self.reference(kind, r.u32()?)?,
                    }
                }
                0x1c => {
                    let offset = r.u32()?;
                    ensure!(
                        self.is_valid_offset(offset),
                        "invalid ETS implements offset"
                    );
                    LiteralValue::EtsImplements { offset }
                }
                9 => LiteralValue::Affiliate { value: r.u16()? },
                0x17 => LiteralValue::BufferIndex { value: r.u32()? },
                0x0a..=0x15 => {
                    let count = r.u32()?;
                    let width = match tag {
                        0x0a..=0x0c => 1,
                        0x0d..=0x0e => 2,
                        0x11 | 0x12 | 0x14 => 8,
                        _ => 4,
                    };
                    let start = r.pos as u32;
                    let size = u64::from(count) * u64::from(width);
                    r.skip(usize::try_from(size)?)?;
                    LiteralValue::TypedArray {
                        count,
                        elements: self.range(start, r.pos)?,
                        width,
                    }
                }
                _ => bail!("unknown literal tag {tag:#x} at {start:#x}"),
            };
            let terminal = matches!(value, LiteralValue::TypedArray { .. });
            values.push(LiteralRecord {
                range: self.range(start, r.pos)?,
                tag,
                value,
            });
            if terminal {
                return Ok(LiteralArray {
                    range: self.range(offset, r.pos)?,
                    raw_count,
                    values,
                });
            }
        }
        ensure!(raw_count % 2 == 0, "odd scalar literal count");
        Ok(LiteralArray {
            range: self.range(offset, r.pos)?,
            raw_count,
            values,
        })
    }
    pub fn typed_array_values(
        &self,
        literal: &LiteralRecord,
        start: u32,
        count: u32,
    ) -> Result<Vec<TypedArrayValue>> {
        let LiteralValue::TypedArray {
            count: total,
            elements,
            width,
        } = literal.value
        else {
            bail!("literal is not a typed array")
        };
        ensure!(
            start <= total && count <= total - start && count as usize <= MAX_ITEMS,
            "invalid typed array page"
        );
        ensure!(matches!(width, 1 | 2 | 4 | 8), "invalid typed array width");
        ensure!(elements.start <= elements.end, "reversed typed array range");
        check_range(
            self.source.len(),
            u64::from(elements.start),
            u64::from(elements.len()),
        )?;
        ensure!(
            u64::from(elements.len()) == u64::from(total) * u64::from(width),
            "typed array range mismatch"
        );
        let mut budget = Budget::new();
        budget.items::<TypedArrayValue>(count as usize)?;
        let mut r = Reader::new(
            &self.source,
            usize::try_from(u64::from(elements.start) + u64::from(start) * u64::from(width))?,
        )?;
        let mut values = Vec::with_capacity(count as usize);
        for index in start..start + count {
            let raw_bits = match width {
                1 => u64::from(r.u8()?),
                2 => u64::from(r.u16()?),
                4 => u64::from(r.u32()?),
                8 => r.u64()?,
                _ => unreachable!(),
            };
            let string = if literal.tag == 0x15 {
                Some(self.string_budget(raw_bits as u32, &mut budget)?)
            } else {
                None
            };
            values.push(TypedArrayValue {
                index,
                raw_bits,
                string,
            });
        }
        Ok(values)
    }
    pub fn module(&self, offset: u32) -> Result<ModuleRecord> {
        let mut r = self.reader(offset)?;
        let mut budget = Budget::new();
        let literal_count = r.u32()?;
        let n = r.u32()?;
        let n = r.count(n, 4, "module requests")?;
        budget.items::<String>(n)?;
        budget.items::<u32>(n)?;
        let mut module_request_offsets = Vec::with_capacity(n);
        let mut module_requests = Vec::with_capacity(n);
        for _ in 0..n {
            let off = r.u32()?;
            module_request_offsets.push(off);
            module_requests.push(self.string_budget(off, &mut budget)?.value);
        }
        let mut entries = Vec::new();
        let mut import_slot = 0u32;
        let mut export_slot = 0u32;
        let mut previous_local_name: Option<String> = None;
        for kind in [
            ModuleEntryKind::RegularImport,
            ModuleEntryKind::NamespaceImport,
            ModuleEntryKind::LocalExport,
            ModuleEntryKind::IndirectExport,
            ModuleEntryKind::StarExport,
        ] {
            let width = match kind {
                ModuleEntryKind::RegularImport | ModuleEntryKind::IndirectExport => 10,
                ModuleEntryKind::NamespaceImport => 6,
                ModuleEntryKind::LocalExport => 8,
                ModuleEntryKind::StarExport => 2,
            };
            let n = r.u32()?;
            let n = r.count(n, width, "module entries")?;
            budget.items::<ModuleEntry>(n)?;
            ensure!(entries.len() + n <= MAX_ITEMS, "too many module entries");
            for _ in 0..n {
                let start = r.pos as u32;
                let local_name_offset = if matches!(
                    kind,
                    ModuleEntryKind::RegularImport
                        | ModuleEntryKind::NamespaceImport
                        | ModuleEntryKind::LocalExport
                ) {
                    Some(r.u32()?)
                } else {
                    None
                };
                let export_name_offset = if matches!(
                    kind,
                    ModuleEntryKind::LocalExport | ModuleEntryKind::IndirectExport
                ) {
                    Some(r.u32()?)
                } else {
                    None
                };
                let import_name_offset = if matches!(
                    kind,
                    ModuleEntryKind::RegularImport | ModuleEntryKind::IndirectExport
                ) {
                    Some(r.u32()?)
                } else {
                    None
                };
                let module_request_index = if kind != ModuleEntryKind::LocalExport {
                    Some(r.u16()?)
                } else {
                    None
                };
                if let Some(index) = module_request_index {
                    ensure!(
                        (index as usize) < module_requests.len(),
                        "module request index out of bounds"
                    );
                }
                let local_name = local_name_offset
                    .map(|o| self.string_budget(o, &mut budget).map(|s| s.value))
                    .transpose()?;
                let import_name = import_name_offset
                    .map(|o| self.string_budget(o, &mut budget).map(|s| s.value))
                    .transpose()?;
                let export_name = export_name_offset
                    .map(|o| self.string_budget(o, &mut budget).map(|s| s.value))
                    .transpose()?;
                let slot = if matches!(
                    kind,
                    ModuleEntryKind::RegularImport | ModuleEntryKind::NamespaceImport
                ) {
                    let slot = import_slot;
                    import_slot += 1;
                    Some(slot)
                } else if kind == ModuleEntryKind::LocalExport {
                    if previous_local_name
                        .as_ref()
                        .is_some_and(|previous| Some(previous) != local_name.as_ref())
                    {
                        export_slot += 1;
                    }
                    budget.charge(local_name.as_ref().map_or(0, String::len))?;
                    previous_local_name = local_name.clone();
                    Some(export_slot)
                } else {
                    None
                };
                entries.push(ModuleEntry {
                    range: self.range(start, r.pos)?,
                    kind,
                    slot,
                    local_name_offset,
                    import_name_offset,
                    export_name_offset,
                    local_name,
                    import_name,
                    export_name,
                    module_request_index,
                });
            }
        }
        Ok(ModuleRecord {
            range: self.range(offset, r.pos)?,
            literal_count,
            module_request_offsets,
            module_requests,
            entries,
        })
    }
    pub fn record_metadata(&self, class: &ClassRecord, name: &str) -> Result<Option<Reference>> {
        let mut fields = class
            .fields
            .iter()
            .filter(|f| f.name == name && f.field_type.primitive == Some("u32"));
        let Some(field) = fields.next() else {
            return Ok(None);
        };
        ensure!(
            fields.next().is_none(),
            "duplicate record metadata field {name}"
        );
        let offset = field
            .value()
            .context("record metadata field has no value")?;
        if offset == 0 || offset == u32::MAX {
            return Ok(None);
        }
        let kind = match name {
            "scopeNames" => ObjectKind::LiteralArray,
            "moduleRecordIdx" => ObjectKind::Module,
            _ => bail!("unknown record metadata field {name}"),
        };
        Ok(Some(self.reference(kind, offset)?))
    }
    pub fn resource_id(&self, literals: &LiteralArray) -> Result<Option<u32>> {
        if !literals.values.len().is_multiple_of(2) {
            return Ok(None);
        }
        let mut fields = std::collections::HashMap::new();
        let mut budget = Budget::new();
        for pair in literals.values.as_chunks::<2>().0 {
            let LiteralValue::Reference {
                reference:
                    Reference {
                        kind: ObjectKind::String,
                        offset,
                    },
            } = pair[0].value
            else {
                return Ok(None);
            };
            fields.insert(self.string_budget(offset, &mut budget)?.value, &pair[1]);
        }
        let Some(id) = fields.get("id") else {
            return Ok(None);
        };
        let LiteralValue::Integer { value } = id.value else {
            return Ok(None);
        };
        if fields
            .get("type")
            .is_some_and(|x| matches!(x.value, LiteralValue::Integer { .. }))
            && fields.contains_key("params")
            && ["bundleName", "moduleName"].iter().all(|k| {
                fields.get(*k).is_some_and(|x| {
                    matches!(
                        x.value,
                        LiteralValue::Reference {
                            reference: Reference {
                                kind: ObjectKind::String,
                                ..
                            }
                        }
                    )
                })
            })
        {
            Ok(Some(value as u32))
        } else {
            Ok(None)
        }
    }
}
