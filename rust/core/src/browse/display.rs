use super::*;
use crate::isa::{Instruction, Isa, OperandKind};
use serde_json::Value;

/// Complete bundled ISA metadata, including chapters, descriptions, encoding
/// formats, widths, prefixes, exceptions, properties and version maps.
pub fn isa_schema() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../../../../modules/abcde/src/commonMain/resources/abcde/isa.json"
    ))?)
}
#[derive(Debug, Clone, Serialize)]
pub struct InstructionDescription {
    pub name: String,
    pub signature: String,
    pub format: String,
    pub width_bytes: u32,
    pub opcode: u8,
    pub prefix: Option<u8>,
    pub group: Value,
    pub instruction: Value,
}
pub fn instruction_descriptions() -> Result<Vec<InstructionDescription>> {
    let schema = isa_schema()?;
    let mut result = Vec::new();
    for group in schema["groups"].as_array().context("ISA groups missing")? {
        let mut group_metadata = group.clone();
        group_metadata
            .as_object_mut()
            .context("invalid ISA group")?
            .remove("instructions");
        for instruction in group["instructions"]
            .as_array()
            .context("ISA instructions missing")?
        {
            let signature = instruction["sig"]
                .as_str()
                .context("ISA signature missing")?;
            let name = signature
                .split_whitespace()
                .next()
                .context("empty signature")?;
            let prefix = if let Some(name) = instruction["prefix"].as_str() {
                Some(
                    schema["prefixes"]
                        .as_array()
                        .context("ISA prefixes missing")?
                        .iter()
                        .find(|p| p["name"].as_str() == Some(name))
                        .and_then(|p| p["opcode_idx"].as_u64())
                        .context("unknown prefix")? as u8,
                )
            } else {
                None
            };
            let formats = instruction["format"]
                .as_array()
                .context("ISA formats missing")?;
            let opcodes = instruction["opcode_idx"]
                .as_array()
                .context("ISA opcodes missing")?;
            ensure!(formats.len() == opcodes.len(), "ISA format count mismatch");
            for (format, opcode) in formats.iter().zip(opcodes) {
                let format = format.as_str().context("ISA format invalid")?;
                let mut bits = 0u32;
                let mut parts = format.split('_');
                while let Some(part) = parts.next() {
                    match part {
                        "pref" | "op" => bits += 8,
                        "none" => {}
                        _ => bits += parts.next().context("missing width")?.parse::<u32>()?,
                    }
                }
                ensure!(bits.is_multiple_of(8), "unaligned ISA encoding");
                result.push(InstructionDescription {
                    name: name.to_owned(),
                    signature: signature.to_owned(),
                    format: format.to_owned(),
                    width_bytes: bits / 8,
                    opcode: opcode.as_u64().context("invalid opcode")? as u8,
                    prefix,
                    group: group_metadata.clone(),
                    instruction: instruction.clone(),
                });
            }
        }
    }
    Ok(result)
}
#[derive(Debug, Clone, Serialize)]
pub struct ScopeLayer {
    pub tag: char,
    pub kind: &'static str,
    pub name: String,
    pub name_index: Option<u32>,
    pub index: Option<u32>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ScopeInfo {
    pub byte_start: usize,
    pub byte_end: usize,
    pub tag: char,
    pub kind: &'static str,
    pub layers: Vec<ScopeLayer>,
    pub method_name: String,
    pub decorated_name: String,
}
fn scope_kind(tag: char) -> Option<&'static str> {
    match tag {
        '~' => Some("class"),
        '>' => Some("instance"),
        '<' => Some("static"),
        '=' => Some("constructor"),
        '*' => Some("function"),
        '&' => Some("namespace"),
        '%' => Some("enum"),
        _ => None,
    }
}
impl ScopeInfo {
    pub fn parse(name: &str, scope_names: &[Option<String>]) -> Result<Option<Self>> {
        let mut budget = Budget::new();
        budget.charge(
            name.len()
                .checked_mul(2)
                .context("scope name size overflow")?,
        )?;
        for (start, _) in name.match_indices('#') {
            let tail = &name[start + 1..];
            let Some(end) = tail.find('#') else { continue };
            let encoded = &tail[..end];
            let mut cursor = 0;
            let mut layers = Vec::new();
            let mut final_tag = None;
            let mut valid = true;
            while cursor < encoded.len() {
                let tag = encoded.as_bytes()[cursor] as char;
                let Some(kind) = scope_kind(tag) else {
                    valid = false;
                    break;
                };
                cursor += 1;
                if cursor == encoded.len() {
                    final_tag = Some(tag);
                    break;
                }
                let mut name_index = None;
                let mut index = None;
                for marker in ['@', '^'] {
                    if encoded.as_bytes().get(cursor) == Some(&(marker as u8)) {
                        cursor += 1;
                        let first = cursor;
                        while encoded
                            .as_bytes()
                            .get(cursor)
                            .is_some_and(u8::is_ascii_hexdigit)
                        {
                            cursor += 1;
                        }
                        if first == cursor {
                            valid = false;
                            break;
                        }
                        let Ok(value) = u32::from_str_radix(&encoded[first..cursor], 16) else {
                            valid = false;
                            break;
                        };
                        if marker == '@' {
                            name_index = Some(value)
                        } else {
                            index = Some(value)
                        }
                    }
                }
                if !valid {
                    break;
                }
                budget.items::<ScopeLayer>(1)?;
                if let Some(value) = name_index
                    .and_then(|i| scope_names.get(i as usize))
                    .and_then(Option::as_ref)
                {
                    budget.charge(value.len())?;
                }
                let layer_name = if let Some(i) = name_index {
                    scope_names
                        .get(i as usize)
                        .and_then(Option::as_ref)
                        .cloned()
                        .unwrap_or_else(|| format!("null@{i}"))
                } else if index.is_some() {
                    String::new()
                } else {
                    "[ANONYMOUS]".to_owned()
                };
                layers.push(ScopeLayer {
                    tag,
                    kind,
                    name: layer_name,
                    name_index,
                    index,
                });
            }
            let Some(tag) = final_tag.filter(|_| valid) else {
                continue;
            };
            let kind = scope_kind(tag).context("invalid scope tag")?;
            let byte_end = start + end + 2;
            let method_name = format!("{}{}", &name[..start], &name[byte_end..]);
            let visible = if method_name.is_empty() {
                "[ANONYMOUS]"
            } else {
                &method_name
            };
            let decorated_name = match tag {
                '=' => "constructor".to_owned(),
                '>' => visible.to_owned(),
                _ => format!("{kind} {visible}"),
            };
            return Ok(Some(Self {
                byte_start: start,
                byte_end,
                tag,
                kind,
                layers,
                method_name,
                decorated_name,
            }));
        }
        Ok(None)
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct DisplayToken {
    /// UTF-8 byte offsets within DisassemblyRow.text.
    pub byte_start: usize,
    pub byte_end: usize,
    pub kind: String,
    pub text: String,
    pub reference: Option<Reference>,
    pub jump_target: Option<u32>,
    pub resource_id: Option<u32>,
    pub hover: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct DisassemblyRow {
    pub instruction: Instruction,
    pub text: String,
    pub tokens: Vec<DisplayToken>,
    pub source_range: ByteRange,
    pub raw_hex: String,
    pub line: Option<i64>,
    pub column: Option<u32>,
}
#[derive(Debug, Clone, Serialize)]
pub struct ResourceLabel {
    pub id: u32,
    pub name: String,
    pub description: Option<String>,
}
impl AbcBrowser {
    pub fn scope_info(&self, method: &MethodRecord) -> Result<Option<ScopeInfo>> {
        // Avoid accessing unrelated class data for ordinary names.
        if !method.name.contains('#') {
            return Ok(None);
        }
        let mut names = Vec::new();
        let mut budget = Budget::new();
        if let Some(class) = method.declaring_type.class {
            let class = self.class(class.offset)?;
            if let Some(reference) = self.record_metadata(&class, "scopeNames")? {
                for value in self.literal_array(reference.offset)?.values {
                    budget.items::<Option<String>>(1)?;
                    names.push(
                        if let LiteralValue::Reference {
                            reference:
                                Reference {
                                    kind: ObjectKind::String,
                                    offset,
                                },
                        } = value.value
                        {
                            Some(self.string_budget(offset, &mut budget)?.value)
                        } else {
                            None
                        },
                    );
                }
            }
        }
        ScopeInfo::parse(&method.name, &names)
    }
    /// Decode one encoding at a time, charging allocations before retaining
    /// instructions. Large/malicious methods cannot bypass the query budget.
    pub fn instructions(&self, code_offset: u32, isa: &Isa) -> Result<Vec<Instruction>> {
        let code = self.code(code_offset)?;
        Ok(self.decode_checked(&code, isa, &mut Budget::new())?.1)
    }
    pub(super) fn decode_checked(
        &self,
        code: &CodeRecord,
        isa: &Isa,
        budget: &mut Budget,
    ) -> Result<(Vec<u8>, Vec<Instruction>, Vec<InstructionDescription>)> {
        budget.charge(code.instructions.len() as usize)?;
        let bytes = self.read_range(code.instructions)?;
        let descriptions = instruction_descriptions()?;
        let mut encodings = std::collections::HashMap::new();
        let mut prefixes = std::collections::HashSet::new();
        for d in &descriptions {
            if let Some(prefix) = d.prefix {
                prefixes.insert(prefix);
            }
            encodings.insert((d.prefix, d.opcode), d.width_bytes as usize);
        }
        let mut decoded = Vec::new();
        let mut offset = 0usize;
        while offset < bytes.len() {
            ensure!(decoded.len() < MAX_ITEMS, "too many decoded instructions");
            let first = bytes[offset];
            let key = if prefixes.contains(&first) {
                (
                    Some(first),
                    *bytes
                        .get(offset + 1)
                        .context("truncated instruction prefix")?,
                )
            } else {
                (None, first)
            };
            let width = *encodings
                .get(&key)
                .context("unknown instruction encoding")?;
            let encoding = bytes
                .get(offset..offset + width)
                .context("truncated instruction encoding")?;
            budget.items::<Instruction>(1)?;
            let mut instruction = isa
                .decode(encoding)?
                .pop()
                .context("empty instruction encoding")?;
            budget.charge(instruction.name.len())?;
            budget.items::<crate::isa::Operand>(instruction.operands.len())?;
            for operand in &instruction.operands {
                budget.charge(operand.name.len())?;
            }
            instruction.offset = offset as u32;
            decoded.push(instruction);
            offset += width;
        }
        Ok((bytes, decoded, descriptions))
    }
    /// Structured display equivalent of the Kotlin parser/comment plugins.
    /// All references are resolved through the owning method's index region.
    pub fn disassemble(&self, method_offset: u32, isa: &Isa) -> Result<Vec<DisassemblyRow>> {
        let method = self.method(method_offset)?;
        let code_ref = method
            .reference(ObjectKind::Code)
            .context("method has no code")?;
        let code = self.code(code_ref.offset)?;
        let mut budget = Budget::new();
        let (bytes, decoded, descriptions) = self.decode_checked(&code, isa, &mut budget)?;
        let boundaries: std::collections::HashSet<u32> = decoded.iter().map(|i| i.offset).collect();
        budget.items::<DisassemblyRow>(decoded.len())?;
        let debug = method
            .reference(ObjectKind::DebugInfo)
            .map(|reference| {
                self.debug_info(reference.offset)
                    .and_then(|info| self.line_number_program(&info))
            })
            .transpose()?;
        let module = if decoded.iter().any(|i| is_external_load(&i.name)) {
            method
                .declaring_type
                .class
                .map(|class| self.class(class.offset))
                .transpose()?
                .map(|class| self.record_metadata(&class, "moduleRecordIdx"))
                .transpose()?
                .flatten()
                .map(|reference| self.module(reference.offset))
                .transpose()?
        } else {
            None
        };
        let mut rows = Vec::with_capacity(decoded.len());
        for instruction in decoded {
            let start = instruction.offset as usize;
            let end = start + instruction.size as usize;
            let raw = &bytes[start..end];
            let description = descriptions
                .iter()
                .find(|d| {
                    d.name == instruction.name
                        && d.width_bytes == instruction.size
                        && d.prefix.map_or(raw[0] == d.opcode, |p| {
                            raw.len() > 1 && raw[0] == p && raw[1] == d.opcode
                        })
                })
                .context("missing ISA description")?;
            let mut text = instruction.name.clone();
            let description_text = serde_json::to_string(description)?;
            budget.charge(description_text.len() + text.len() * 2)?;
            budget.items::<DisplayToken>(instruction.operands.len() + 1)?;
            let mut tokens = vec![DisplayToken {
                byte_start: 0,
                byte_end: text.len(),
                kind: "instruction".to_owned(),
                text: text.clone(),
                reference: None,
                jump_target: None,
                resource_id: None,
                hover: Some(description_text),
            }];
            for (index, operand) in instruction.operands.iter().enumerate() {
                text.push_str(if index == 0 { " " } else { ", " });
                let byte_start = text.len();
                let mut reference = None;
                let mut jump_target = None;
                let mut resource_id = None;
                let mut hover = None;
                let value = match operand.kind {
                    OperandKind::Register => {
                        let v = u32::try_from(operand.value).context("negative register")?;
                        ensure!(v < code.num_vregs + code.num_args, "register outside frame");
                        if v < code.num_vregs {
                            format!("v{v}")
                        } else {
                            match v - code.num_vregs {
                                0 => "FunctionObject".to_owned(),
                                1 => "NewTarget".to_owned(),
                                2 => "this".to_owned(),
                                n => format!("arg{}", n - 3),
                            }
                        }
                    }
                    OperandKind::StringId | OperandKind::MethodId | OperandKind::LiteralId => {
                        let offset =
                            self.resolve_msl(method_offset, u32::try_from(operand.value)?)?;
                        let kind = match operand.kind {
                            OperandKind::StringId => ObjectKind::String,
                            OperandKind::MethodId => ObjectKind::Method,
                            _ => ObjectKind::LiteralArray,
                        };
                        reference = Some(Reference { kind, offset });
                        match kind {
                            ObjectKind::String => serde_json::to_string(
                                &self.string_budget(offset, &mut budget)?.value,
                            )?,
                            ObjectKind::Method => {
                                let target = self.method(offset)?;
                                if target.declaring_type.raw == method.declaring_type.raw {
                                    format!("this.{}", target.name)
                                } else {
                                    let class = target
                                        .declaring_type
                                        .class
                                        .map(|r| self.string(r.offset))
                                        .transpose()?
                                        .map(|s| {
                                            s.value
                                                .trim_start_matches('L')
                                                .trim_end_matches(';')
                                                .to_owned()
                                        })
                                        .unwrap_or_else(|| "<primitive>".to_owned());
                                    format!("{class}.{}", target.name)
                                }
                            }
                            _ => {
                                let literals = self.literal_array(offset)?;
                                resource_id = self.resource_id(&literals)?;
                                hover = Some(serde_json::to_string(&literals)?);
                                format!("literal@{offset:#x}")
                            }
                        }
                    }
                    OperandKind::Float => {
                        let signature = description
                            .signature
                            .split_whitespace()
                            .skip(1)
                            .nth(index)
                            .context("missing float signature")?;
                        if signature.contains("f32") {
                            f32::from_bits(operand.value as u32).to_string()
                        } else {
                            f64::from_bits(operand.value as u64).to_string()
                        }
                    }
                    OperandKind::Signed => {
                        if is_branch(&instruction.name) {
                            let target = i64::from(instruction.offset)
                                .checked_add(operand.value)
                                .context("jump target overflow")?;
                            ensure!(
                                target >= 0 && target < i64::from(code.instructions.len()),
                                "jump outside code"
                            );
                            ensure!(
                                boundaries.contains(&(target as u32)),
                                "jump target is not an instruction boundary"
                            );
                            jump_target = Some(target as u32);
                        }
                        operand.value.to_string()
                    }
                    OperandKind::Unsigned => {
                        let slot = operand.value as u64;
                        if is_external_load(&instruction.name) {
                            if let Some(module) = &module {
                                if let Some(entry) = u32::try_from(slot)
                                    .ok()
                                    .and_then(|slot| module.external_import(slot))
                                {
                                    let request = entry
                                        .module_request_index
                                        .and_then(|i| module.module_requests.get(i as usize))
                                        .context("missing module request")?;
                                    hover = Some(serde_json::to_string(entry)?);
                                    format!(
                                        "import {} from {}",
                                        entry.import_name.as_deref().unwrap_or("*"),
                                        serde_json::to_string(request)?
                                    )
                                } else {
                                    slot.to_string()
                                }
                            } else {
                                slot.to_string()
                            }
                        } else {
                            slot.to_string()
                        }
                    }
                };
                budget.charge(value.len() * 2 + hover.as_ref().map_or(0, String::len))?;
                text.push_str(&value);
                tokens.push(DisplayToken {
                    byte_start,
                    byte_end: text.len(),
                    kind: format!("{:?}", operand.kind),
                    text: value,
                    reference,
                    jump_target,
                    resource_id,
                    hover,
                });
            }
            let position = debug
                .as_ref()
                .and_then(|d| d.position_at(instruction.offset));
            let source_range = ByteRange {
                start: code.instructions.start + instruction.offset,
                end: code.instructions.start + instruction.offset + instruction.size,
            };
            let raw_hex = raw.iter().map(|byte| format!("{byte:02X}")).collect();
            rows.push(DisassemblyRow {
                instruction,
                text,
                tokens,
                source_range,
                raw_hex,
                line: position.map(|p| p.line),
                column: position.map(|p| p.column),
            });
        }
        Ok(rows)
    }
}
fn is_external_load(name: &str) -> bool {
    [
        "ldexternalmodulevar",
        "ldsendableexternalmodulevar",
        "ldlazymodulevar",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
}
fn is_branch(name: &str) -> bool {
    name == "jmp"
        || name.starts_with("jeq")
        || name.starts_with("jne")
        || name.starts_with("jstricteq")
        || name.starts_with("jnstricteq")
}
/// Resolve resource IDs using any resource index implementation. No UI styles or
/// package I/O are imposed by core. Missing resources keep their literal token.
pub fn decorate_resources(
    rows: &mut [DisassemblyRow],
    mut resolve: impl FnMut(u32) -> Result<Option<ResourceLabel>>,
) -> Result<()> {
    for row in rows {
        for token in &mut row.tokens {
            if let Some(id) = token.resource_id
                && let Some(resource) = resolve(id)?
            {
                ensure!(
                    resource.id == id,
                    "resource resolver returned mismatched ID"
                );
                token.text = format!("$r({})", serde_json::to_string(&resource.name)?);
                token.hover = Some(serde_json::to_string(&resource)?);
            }
        }
        let mut text = String::new();
        for (i, token) in row.tokens.iter_mut().enumerate() {
            if i > 0 {
                text.push_str(if i == 1 { " " } else { ", " });
            }
            token.byte_start = text.len();
            text.push_str(&token.text);
            token.byte_end = text.len();
        }
        row.text = text;
    }
    Ok(())
}
