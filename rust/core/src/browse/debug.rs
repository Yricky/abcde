use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct DebugInfo {
    pub range: ByteRange,
    pub line_start: u32,
    pub parameter_name_offsets: Vec<u32>,
    pub parameter_names: Vec<Option<String>>,
    pub constant_pool: ByteRange,
    /// Raw ULEB-decoded words, matching the Kotlin metadata view. Signed LNP
    /// operands are decoded from the original byte range during evaluation.
    pub constants: Vec<u32>,
    pub line_number_program_index: u32,
    pub line_number_program_offset: Option<u32>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DebugEventKind {
    Position,
    StartLocal {
        register: i32,
        name_offset: u32,
        type_offset: u32,
        signature_offset: Option<u32>,
    },
    EndLocal {
        register: i32,
    },
    RestartLocal {
        register: i32,
    },
    SetFile {
        name_offset: u32,
    },
    SetSourceCode {
        source_offset: u32,
    },
    PrologueEnd,
    EpilogueBegin,
}
#[derive(Debug, Clone, Serialize)]
pub struct DebugEvent {
    pub opcode_offset: u32,
    pub address: u32,
    pub line: i64,
    pub column: u32,
    pub event: DebugEventKind,
}
#[derive(Debug, Clone, Serialize)]
pub struct LineNumberState {
    pub range: ByteRange,
    pub constant_bytes_consumed: u32,
    pub source_code_offset: Option<u32>,
    pub events: Vec<DebugEvent>,
}
impl LineNumberState {
    pub fn position_at(&self, address: u32) -> Option<&DebugEvent> {
        self.events.iter().find(|event| {
            event.address == address
                && event.line >= 0
                && matches!(
                    event.event,
                    DebugEventKind::Position
                        | DebugEventKind::SetFile { .. }
                        | DebugEventKind::StartLocal { .. }
                )
        })
    }
}
impl AbcBrowser {
    pub fn debug_info(&self, offset: u32) -> Result<DebugInfo> {
        let mut budget = Budget::new();
        let mut r = self.reader(offset)?;
        let line_start = r.uleb()?;
        let n = r.uleb()?;
        let n = r.count(n, 1, "debug parameters")?;
        budget.items::<Option<String>>(n)?;
        budget.items::<u32>(n)?;
        let mut parameter_name_offsets = Vec::with_capacity(n);
        let mut parameter_names = Vec::with_capacity(n);
        for _ in 0..n {
            let off = r.uleb()?;
            parameter_name_offsets.push(off);
            parameter_names.push(if off == 0 {
                None
            } else {
                Some(self.string_budget(off, &mut budget)?.value)
            });
        }
        let size = r.uleb()?;
        let start = r.pos as u32;
        r.skip(size as usize)?;
        let constant_pool = self.range(start, r.pos)?;
        let pool = self.source.view(u64::from(start), u64::from(size))?;
        let mut cp = Reader::new(&pool, 0)?;
        let mut constants = Vec::new();
        while cp.remaining() != 0 {
            ensure!(constants.len() < MAX_ITEMS, "too many debug constants");
            budget.items::<u32>(1)?;
            constants.push(raw_leb_word(&mut cp)?);
        }
        let line_number_program_index = r.uleb()?;
        let table = self.header()?.line_number_programs;
        let line_number_program_offset = if line_number_program_index < table.count {
            Some(
                self.reference(
                    ObjectKind::DebugInfo,
                    self.resolve_index(table, line_number_program_index)?,
                )?
                .offset,
            )
        } else {
            None
        };
        Ok(DebugInfo {
            range: self.range(offset, r.pos)?,
            line_start,
            parameter_name_offsets,
            parameter_names,
            constant_pool,
            constants,
            line_number_program_index,
            line_number_program_offset,
        })
    }
    pub fn line_number_program(&self, info: &DebugInfo) -> Result<LineNumberState> {
        let offset = info
            .line_number_program_offset
            .context("debug LNP index out of bounds")?;
        let mut r = self.reader(offset)?;
        ensure!(
            info.constant_pool.start <= info.constant_pool.end,
            "reversed constant pool range"
        );
        let pool = self.source.view(
            u64::from(info.constant_pool.start),
            u64::from(info.constant_pool.len()),
        )?;
        let mut cp = Reader::new(&pool, 0)?;
        let mut budget = Budget::new();
        let mut events = Vec::new();
        let mut address = 0u32;
        let mut line = i64::from(info.line_start);
        let mut column = 0;
        let mut source_code_offset = None;
        let mut steps = 0usize;
        loop {
            steps += 1;
            ensure!(
                steps <= MAX_ITEMS,
                "resource_limit: LNP exceeds one million operations"
            );
            let opcode_offset = r.pos as u32;
            let opcode = r.u8()?;
            let event = match opcode {
                0 => break,
                1 => {
                    address = address
                        .checked_add(cp.uleb()?)
                        .context("LNP address overflow")?;
                    None
                }
                2 => {
                    line = line
                        .checked_add(i64::from(cp.sleb()?))
                        .context("LNP line overflow")?;
                    None
                }
                3 | 4 => {
                    let register = r.sleb()?;
                    let name_offset = cp.uleb()?;
                    let type_offset = cp.uleb()?;
                    let signature_offset = if opcode == 4 { Some(cp.uleb()?) } else { None };
                    for off in [Some(name_offset), Some(type_offset), signature_offset]
                        .into_iter()
                        .flatten()
                        .filter(|&off| off != 0)
                    {
                        self.reference(ObjectKind::String, off)?;
                    }
                    Some(DebugEventKind::StartLocal {
                        register,
                        name_offset,
                        type_offset,
                        signature_offset,
                    })
                }
                5 => Some(DebugEventKind::EndLocal {
                    register: r.sleb()?,
                }),
                6 => Some(DebugEventKind::RestartLocal {
                    register: r.sleb()?,
                }),
                7 => Some(DebugEventKind::PrologueEnd),
                8 => Some(DebugEventKind::EpilogueBegin),
                9 => {
                    let name_offset = cp.uleb()?;
                    if name_offset == 0 {
                        None
                    } else {
                        self.reference(ObjectKind::String, name_offset)?;
                        Some(DebugEventKind::SetFile { name_offset })
                    }
                }
                10 => {
                    let source_offset = cp.uleb()?;
                    if source_offset == 0 {
                        None
                    } else {
                        self.reference(ObjectKind::String, source_offset)?;
                        source_code_offset = Some(source_offset);
                        Some(DebugEventKind::SetSourceCode { source_offset })
                    }
                }
                11 => {
                    column = cp.uleb()?;
                    Some(DebugEventKind::Position)
                }
                _ => {
                    let adjusted = u32::from(opcode - 12);
                    address = address
                        .checked_add(adjusted / 15)
                        .context("LNP address overflow")?;
                    line = line
                        .checked_add(i64::from(adjusted % 15) - 4)
                        .context("LNP line overflow")?;
                    Some(DebugEventKind::Position)
                }
            };
            if let Some(event) = event {
                budget.items::<DebugEvent>(1)?;
                events.push(DebugEvent {
                    opcode_offset,
                    address,
                    line,
                    column,
                    event,
                });
            }
        }
        Ok(LineNumberState {
            range: self.range(offset, r.pos)?,
            constant_bytes_consumed: cp.pos as u32,
            source_code_offset,
            events,
        })
    }
}

// A constant pool mixes ULEB and SLEB operands. This raw metadata view retains
// low 32 bits of either valid form; evaluation uses the opcode-specific reader.
fn raw_leb_word(r: &mut Reader<'_>) -> Result<u32> {
    let mut result = 0u32;
    for index in 0..5 {
        let byte = r.u8()?;
        ensure!(
            index != 4 || matches!(byte, 0..=15 | 0x78..=0x7f),
            "debug constant LEB128 overflow"
        );
        result |= u32::from(byte & 0x7f) << (index * 7);
        if byte & 0x80 == 0 {
            return Ok(result);
        }
    }
    bail!("unterminated debug constant")
}
