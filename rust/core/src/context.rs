//! Whole-ABC structural facts and bounded, explicitly selected context templates.
//! Discovery never invokes JavaScript lowering and never guesses an empty outer
//! environment for an arbitrary method. Only verified ESM entries seed paths.
use crate::{
    abc::{Abc, Method},
    isa::{Instruction, Isa, OperandKind},
    lexical::Capture,
    metadata::{Literal, ModuleRecord},
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug, Serialize)]
pub struct Diagnostic {
    pub method: Option<u32>,
    pub context_id: Option<String>,
    pub message: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct MethodFact {
    pub method: u32,
    pub name: String,
    pub record: String,
    pub function_kind: u8,
    pub has_code: bool,
    pub decoded: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct RequestFact {
    pub request: String,
    pub resolved_same_abc_esm: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct RecordFieldFact {
    pub name_offset: u32,
    pub name: Option<String>,
    pub value: Option<u32>,
}
#[derive(Clone, Debug, Serialize)]
pub struct RecordFact {
    pub fields: Vec<RecordFieldFact>,
    pub record: String,
    pub metadata: Option<ModuleRecord>,
    pub requests: Vec<RequestFact>,
    pub entry_method: Option<u32>,
    pub verified_root: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct CreationFact {
    pub id: String,
    pub owner_method: u32,
    pub instruction_offset: u32,
    pub opcode: String,
    pub target_method: Option<u32>,
    pub reference_index: Option<u32>,
    pub role: String,
    pub length: Option<u32>,
    pub member_index: Option<usize>,
    pub member_key: Option<Literal>,
    pub literal_kind: Option<crate::metadata::LiteralMethodKind>,
    pub valid_local_target: bool,
    pub ownership_proven: bool,
}
struct CreationReference {
    target: Option<u32>,
    reference: Option<u32>,
    role: &'static str,
    length: Option<u32>,
    member: Option<(usize, Option<Literal>, crate::metadata::LiteralMethodKind)>,
    proven: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct ContextFact {
    pub id: String,
    pub method: u32,
    pub parent_context: Option<String>,
    pub creation_id: Option<String>,
    pub role: String,
    pub capture: Capture,
    pub creation_length: Option<u32>,
    pub module_initialized: Vec<u32>,
    /// Export slot -> entry store PC reached before any possible call.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub module_initialized_before_call: BTreeMap<u32, u32>,
    /// False when unknown writes or incomplete analysis prevent a native live-binding proof.
    pub module_state_proven: bool,
    pub module_entry: u32,
    pub depth: usize,
}
#[derive(Clone, Debug, Serialize)]
pub struct ModuleBindingRequirement {
    pub record: String,
    pub slot: u32,
    pub binding: String,
    pub initialized_at_creation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub initialization_before_call_pc: Option<u32>,
}
/// An owned contextual IR body, not a complete callable function/module. Its
/// lexical slots must be shared native bindings, not values passed by copy.
pub struct ContextTemplate {
    pub lowered: crate::lower::Lowered,
    pub context: ContextFact,
    pub function_kind: u8,
    pub arrow: bool,
    pub runtime_name: String,
    pub runtime_length: u32,
    pub required_lexical: Vec<crate::lexical::Slot>,
    pub required_module: Vec<ModuleBindingRequirement>,
}
#[derive(Serialize)]
pub struct ContextIndex {
    pub abc_fingerprint: String,
    pub methods: Vec<MethodFact>,
    pub records: Vec<RecordFact>,
    pub creations: Vec<CreationFact>,
    pub sendable_classes: Vec<crate::sendable::SendableClass>,
    #[serde(skip)]
    shared_budget: usize,
    pub contexts: Vec<ContextFact>,
    pub diagnostics: Vec<Diagnostic>,
    pub truncated: bool,
    pub diagnostics_truncated: bool,
    pub structural_truncated: bool,
    #[serde(skip)]
    modules: BTreeMap<u32, crate::module::State>,
    #[serde(skip)]
    certified: BTreeMap<String, String>,
    #[serde(skip)]
    abc_binding: String,
}
fn fingerprint(abc: &Abc) -> Result<String> {
    struct HashWriter(Sha256);
    impl std::io::Write for HashWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.update(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter(Sha256::new());
    let mut cursor = abc.source.cursor();
    std::io::copy(&mut cursor, &mut writer)?;
    // A caller can replace a public method range with one from another source.
    // Bind those bytes explicitly; serialization intentionally performs no I/O.
    for method in &abc.methods {
        if let Some(crate::abc::Code {
            bytes:
                crate::abc::Bytecode::Range {
                    source,
                    offset,
                    length,
                },
            ..
        }) = &method.code
        {
            let mut cursor = source.view(*offset, u64::from(*length))?.cursor();
            std::io::copy(&mut cursor, &mut writer)?;
        }
    }
    // Public parsed method/code metadata can be edited by library callers.
    serde_json::to_writer(&mut writer, abc)?;
    Ok(format!("{:x}", writer.0.finalize()))
}
impl ContextIndex {
    fn diagnostic(
        &mut self,
        method: Option<u32>,
        context_id: Option<String>,
        message: impl Into<String>,
    ) {
        if self.diagnostics.len() < 500_000 {
            self.diagnostics.push(Diagnostic {
                method,
                context_id,
                message: message.into(),
            });
        } else {
            self.truncated = true;
            self.diagnostics_truncated = true;
        }
    }
    fn edge(&mut self, abc: &Abc, owner: &Method, i: &Instruction, edge: CreationReference) {
        let CreationReference {
            target,
            reference,
            role,
            length,
            member,
            proven,
        } = edge;
        if self.creations.len() >= 1_000_000 {
            self.truncated = true;
            self.structural_truncated = true;
            return;
        }
        let member_index = member.as_ref().map(|m| m.0);
        let valid = target
            .and_then(|t| abc.method(t))
            .is_some_and(|m| m.class_name == owner.class_name);
        let id = format!(
            "m{:x}/pc{:x}/{}",
            owner.offset,
            i.offset,
            member_index.map_or_else(|| "direct".into(), |n| format!("literal{n}"))
        );
        if !valid {
            self.diagnostic(
                Some(owner.offset),
                None,
                format!("invalid_or_cross_record_target: {id} -> {target:?}"),
            );
        }
        self.creations.push(CreationFact {
            id,
            owner_method: owner.offset,
            instruction_offset: i.offset,
            opcode: i.name.clone(),
            target_method: target,
            reference_index: reference,
            role: role.into(),
            length,
            member_index,
            member_key: member.as_ref().and_then(|m| m.1.clone()),
            literal_kind: member.map(|m| m.2),
            valid_local_target: valid,
            ownership_proven: proven && valid,
        });
    }
    fn scan(&mut self, abc: &Abc, owner: &Method, instructions: &[Instruction]) {
        for i in instructions {
            if i.name == crate::sendable::DEFINE {
                match crate::sendable::decode(abc, owner, i) {
                    Ok(class) => {
                        let Some(remaining) =
                            self.shared_budget.checked_sub(class.structural_cost())
                        else {
                            self.truncated = true;
                            self.structural_truncated = true;
                            continue;
                        };
                        self.shared_budget = remaining;
                        self.edge(
                            abc,
                            owner,
                            i,
                            CreationReference {
                                target: Some(class.constructor),
                                reference: i.operand(1).ok().and_then(|n| u32::try_from(n).ok()),
                                role: "constructor",
                                length: None,
                                member: None,
                                proven: true,
                            },
                        );
                        for (index, member) in class.members.iter().enumerate() {
                            self.edge(
                                abc,
                                owner,
                                i,
                                CreationReference {
                                    target: Some(member.method),
                                    reference: None,
                                    length: None,
                                    role: if member.is_static {
                                        "static_method"
                                    } else {
                                        "instance_method"
                                    },
                                    member: Some((
                                        index * 3 + 1,
                                        Some(Literal::String(member.key.clone())),
                                        member.kind,
                                    )),
                                    proven: true,
                                },
                            );
                        }
                        self.sendable_classes.push(class);
                        continue;
                    }
                    // Keep unproven direct/literal references available below.
                    Err(error) => self.diagnostic(
                        Some(owner.offset),
                        None,
                        format!("invalid_sendable_class at 0x{:x}: {error:#}", i.offset),
                    ),
                }
            }
            let ordinary_class = i.name == "defineclasswithbuffer";
            let class = ordinary_class
                || i.name.ends_with(".defineclasswithbuffer")
                || i.name == crate::sendable::DEFINE;
            if let Some(op) = i.operands.iter().find(|o| o.kind == OperandKind::MethodId) {
                let reference = u32::try_from(op.value).ok();
                let target = reference.and_then(|r| abc.resolve_id(owner, r).ok());
                self.edge(
                    abc,
                    owner,
                    i,
                    CreationReference {
                        target,
                        reference,
                        length: if i.name == "definefunc" {
                            i.operands.last().and_then(|o| u32::try_from(o.value).ok())
                        } else {
                            None
                        },
                        role: if class {
                            "constructor_reference"
                        } else if i.name == "definefunc" {
                            "function"
                        } else {
                            "method_reference"
                        },
                        member: None,
                        proven: false,
                    },
                );
            }
            let literal = i.operands.iter().find(|o| o.kind == OperandKind::LiteralId);
            let Some(literal) = literal else { continue };
            let values = u32::try_from(literal.value)
                .map_err(anyhow::Error::from)
                .and_then(|r| abc.resolve_id(owner, r))
                .and_then(|r| abc.literals(r));
            let values = match values {
                Ok(v) => v,
                Err(e) => {
                    self.diagnostic(
                        Some(owner.offset),
                        None,
                        format!("literal_reference at 0x{:x}: {e:#}", i.offset),
                    );
                    continue;
                }
            };
            let layout_count = if class {
                match values.last() {
                    Some(Literal::Integer(n))
                        if *n >= 0
                            && (values.len() - 1).is_multiple_of(3)
                            && (*n as usize) <= (values.len() - 1) / 3 =>
                    {
                        Some(*n as usize)
                    }
                    _ => None,
                }
            } else {
                None
            };
            let layout_valid = layout_count.is_some()
                && values[..values.len() - 1]
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .all(|t| {
                        matches!(
                            t,
                            [
                                Literal::String(_),
                                Literal::Method { .. },
                                Literal::MethodAffiliate(_)
                            ]
                        )
                    });
            if ordinary_class && !layout_valid {
                self.diagnostic(
                    Some(owner.offset),
                    None,
                    format!(
                        "invalid_class_buffer at 0x{:x}: ownership unproven",
                        i.offset
                    ),
                );
            }
            if ordinary_class
                && layout_valid
                && let Some(edge) = self.creations.last_mut().filter(|e| {
                    e.owner_method == owner.offset
                        && e.instruction_offset == i.offset
                        && e.member_index.is_none()
                })
            {
                edge.role = "constructor".into();
                edge.ownership_proven = edge.valid_local_target;
            }
            let object = i.name == "createobjectwithbuffer"
                && crate::bindings::object_method_layout(&values);
            for (n, value) in values.iter().enumerate() {
                if let Literal::Method { offset, kind } = value {
                    let member = n / 3;
                    let object_length = match values.get(n + 1) {
                        Some(Literal::MethodAffiliate(length))
                            if object
                                && abc
                                    .method(*offset)
                                    .is_some_and(|m| matches!(m.function_kind(), 0 | 4)) =>
                        {
                            Some(u32::from(*length))
                        }
                        _ => None,
                    };
                    let role = if object_length.is_some() {
                        "object_method"
                    } else if ordinary_class && layout_valid {
                        if member < layout_count.unwrap() {
                            "instance_method"
                        } else {
                            "static_method"
                        }
                    } else {
                        "literal_method_reference"
                    };
                    self.edge(
                        abc,
                        owner,
                        i,
                        CreationReference {
                            target: Some(*offset),
                            reference: None,
                            role,
                            length: object_length,
                            member: Some((
                                n,
                                n.checked_sub(1).and_then(|p| values.get(p)).cloned(),
                                *kind,
                            )),
                            proven: (ordinary_class && layout_valid) || object_length.is_some(),
                        },
                    );
                }
            }
        }
    }
    pub fn build(abc: &Abc, isa: &Isa) -> Result<Self> {
        let abc_binding = fingerprint(abc)?;
        let mut index = Self {
            abc_fingerprint: abc_binding.clone(),
            abc_binding,
            certified: BTreeMap::new(),
            methods: vec![],
            records: vec![],
            creations: vec![],
            sendable_classes: vec![],
            shared_budget: 1_000_000,
            contexts: vec![],
            diagnostics: vec![],
            truncated: false,
            diagnostics_truncated: false,
            structural_truncated: false,
            modules: BTreeMap::new(),
        };
        // Decoded instructions live for one method only, including malformed peers.
        for method in &abc.methods {
            let mut fact = MethodFact {
                method: method.offset,
                name: method.name.clone(),
                record: method.class_name.clone(),
                function_kind: method.function_kind(),
                has_code: method.code.is_some(),
                decoded: false,
            };
            if let Some(code) = &method.code {
                match code.decode(isa) {
                    Ok(instructions) => {
                        fact.decoded = true;
                        index.scan(abc, method, &instructions);
                    }
                    Err(e) => {
                        index.diagnostic(Some(method.offset), None, format!("decode_failed: {e:#}"))
                    }
                }
            }
            index.methods.push(fact);
        }
        for class in &abc.classes {
            let metadata = match abc.module_record(&class.name) {
                Ok(m) => m,
                Err(e) => {
                    index.diagnostic(None, None, format!("record {}: {e:#}", class.name));
                    None
                }
            };
            let entry = abc.module_entry(&class.name).ok();
            let verified_root = metadata.is_some()
                && crate::module::check_flags(abc, &class.name, true).is_ok()
                && entry.is_some_and(|m| {
                    m.function_kind() == 1
                        && m.code.as_ref().is_some_and(|c| c.num_args == 3)
                        && abc.check_default_call_type(m).is_ok()
                });
            let requests = metadata
                .as_ref()
                .map(|m| {
                    m.module_requests
                        .iter()
                        .map(|r| RequestFact {
                            request: r.clone(),
                            resolved_same_abc_esm: abc.is_esm_request(r).unwrap_or(false),
                        })
                        .collect()
                })
                .unwrap_or_default();
            if verified_root && index.contexts.len() >= 500_000 {
                index.truncated = true;
                index.diagnostic(entry.map(|e| e.offset), None, "context_root_budget");
            }
            if verified_root && index.contexts.len() < 500_000 {
                let method = entry.unwrap();
                index.modules.insert(
                    method.offset,
                    crate::module::State {
                        entry: method.offset,
                        slots: metadata
                            .as_ref()
                            .unwrap()
                            .local_exports
                            .iter()
                            .map(|e| e.slot)
                            .collect(),
                        initialized: BTreeSet::new(),
                        before_call: BTreeMap::new(),
                    },
                );
                index.contexts.push(ContextFact {
                    id: format!("root/m{:x}", method.offset),
                    method: method.offset,
                    parent_context: None,
                    creation_id: None,
                    role: "module_entry".into(),
                    capture: Capture::default(),
                    creation_length: None,
                    module_initialized: vec![],
                    module_initialized_before_call: BTreeMap::new(),
                    module_state_proven: true,
                    module_entry: method.offset,
                    depth: 0,
                });
            }
            index.records.push(RecordFact {
                fields: class
                    .fields
                    .iter()
                    .map(|f| RecordFieldFact {
                        name_offset: f.name_offset,
                        name: abc.string(f.name_offset).ok(),
                        value: f.value,
                    })
                    .collect(),
                record: class.name.clone(),
                metadata,
                requests,
                entry_method: entry.map(|e| e.offset),
                verified_root,
            });
        }
        index.discover(abc, isa);
        for context in &index.contexts {
            index.certified.insert(
                context.id.clone(),
                format!("{:x}", Sha256::digest(serde_json::to_vec(context)?)),
            );
        }
        Ok(index)
    }
    fn discover(&mut self, abc: &Abc, isa: &Isa) {
        let mut edges = BTreeMap::<u32, Vec<usize>>::new();
        for (n, e) in self.creations.iter().enumerate() {
            edges.entry(e.owner_method).or_default().push(n);
        }
        let mut queue: VecDeque<_> = (0..self.contexts.len()).collect();
        let mut counts = BTreeMap::<u32, usize>::new();
        let mut visits = 0;
        let mut capture_cost = 0usize;
        let mut budget_roots = BTreeSet::new();
        let mut unsafe_environments = BTreeSet::new();
        let mut unsafe_modules = BTreeSet::new();
        while let Some(n) = queue.pop_front() {
            let parent = self.contexts[n].clone();
            let mut module = self.modules[&parent.module_entry].clone();
            module.initialized = parent.module_initialized.iter().copied().collect();
            module.before_call = parent.module_initialized_before_call.clone();
            let proof = (|| -> Result<_> {
                let method = abc.method(parent.method).context("invalid method")?;
                abc.check_default_call_type(method)?;
                let code = method.code.as_ref().context("no code")?;
                ensure!(
                    code.num_args >= 3
                        && code
                            .num_args
                            .checked_add(code.num_vregs)
                            .is_some_and(|n| n <= 65536),
                    "invalid discovery calling convention"
                );
                ensure!(
                    matches!(
                        parent.role.as_str(),
                        "module_entry" | "function" | "object_method"
                    ),
                    "NEEDS_CONTEXT: class assembly/protocol required for discovery"
                );
                ensure!(
                    if parent.role == "object_method" {
                        matches!(method.function_kind(), 0 | 4)
                    } else {
                        matches!(method.function_kind(), 1 | 2 | 4 | 6 | 7)
                    },
                    "NEEDS_CONTEXT: unsupported function protocol"
                );
                ensure!(
                    edges.get(&parent.method).into_iter().flatten().all(|&n| {
                        let edge = &self.creations[n];
                        edge.opcode == "definefunc"
                            || (matches!(
                                edge.opcode.as_str(),
                                "defineclasswithbuffer" | "createobjectwithbuffer"
                            ) && edge.ownership_proven)
                    }),
                    "NEEDS_CONTEXT: unmodeled creation or class-buffer capture protocol"
                );
                let raw = code.decode(isa)?;
                let concurrent = crate::concurrent::normalize(abc, method, &raw)?;
                let raw = concurrent
                    .as_ref()
                    .map_or(raw.as_slice(), |c| c.instructions.as_slice());
                let (mut instructions, layout) = match crate::async_recovery::normalize(
                    method,
                    raw,
                    parent.module_entry,
                    matches!(method.function_kind(), 4 | 7)
                        && matches!(parent.role.as_str(), "function" | "object_method"),
                )? {
                    Some(async_body) => (
                        std::borrow::Cow::Owned(async_body.instructions),
                        async_body.layout,
                    ),
                    None => {
                        let checked = crate::exception::ExceptionLayout::checked(code, raw)?;
                        (checked.instructions, checked.layout)
                    }
                };
                // Only the verified private completion comparison may
                // consume Hole. Preserve independent discovery for other
                // iterator shapes where source contraction is unavailable.
                let mut scopes = BTreeMap::new();
                let mut verified = None;
                if instructions.iter().any(|i| i.name == "getiterator")
                    && instructions.iter().any(|i| {
                        matches!(
                            i.name.strip_prefix("wide.").unwrap_or(&i.name),
                            "ldhole" | "newlexenv" | "newlexenvwithname"
                        )
                    })
                    && let Ok(iterations) = crate::iteration::Iterations::verify(
                        abc,
                        method,
                        code,
                        &instructions,
                        &layout,
                    )
                {
                    scopes = iterations.scopes(&instructions, &layout);
                    iterations.hide_completion_sentinels(instructions.to_mut());
                    verified = Some(iterations);
                }
                let completions = crate::completion::Completions::verify(
                    code,
                    &instructions,
                    &layout,
                    verified.as_ref(),
                );
                if !completions.is_empty() {
                    completions.normalize(instructions.to_mut());
                }
                let graph = crate::cfg::Graph::build_for_discovery(&instructions, &layout)?;
                let object_sites = edges
                    .get(&parent.method)
                    .into_iter()
                    .flatten()
                    .map(|&n| &self.creations[n])
                    .filter(|edge| edge.role == "object_method")
                    .map(|edge| edge.instruction_offset)
                    .collect();
                let renewals =
                    crate::lexical::Renewals::verify(code, &instructions, &layout, &object_sites);
                crate::lexical::discover(
                    method,
                    &instructions,
                    crate::lexical::Control {
                        graph: &graph,
                        layout: &layout,
                        scopes: &scopes,
                        renewals: &renewals,
                    },
                    &parent.capture,
                    &module,
                    &object_sites,
                    &mut visits,
                )
            })();
            let proof = match proof {
                Ok(p) => p,
                Err(e) => {
                    let writes = abc
                        .method(parent.method)
                        .and_then(|m| m.code.as_ref())
                        .and_then(|code| code.decode(isa).ok())
                        .map(|instructions| {
                            let unknown = edges.get(&parent.method).is_some_and(|e| !e.is_empty())
                                || instructions.iter().any(|i| {
                                    crate::effects::discovery_effect(i)
                                        == crate::effects::Effect::Unproven
                                });
                            (
                                unknown
                                    || instructions.iter().any(|i| {
                                        i.name.strip_prefix("wide.").unwrap_or(&i.name)
                                            == "stlexvar"
                                    }),
                                unknown
                                    || instructions.iter().any(|i| {
                                        i.name.strip_prefix("wide.").unwrap_or(&i.name)
                                            == "stmodulevar"
                                    }),
                            )
                        })
                        .unwrap_or((true, true));
                    if writes.0 {
                        unsafe_environments.extend(
                            parent
                                .capture
                                .environments()
                                .into_iter()
                                .map(|(owner, site)| (parent.module_entry, owner, site)),
                        );
                    }
                    if writes.1 {
                        unsafe_modules
                            .extend(module.slots.iter().map(|&slot| (parent.module_entry, slot)));
                    }
                    self.diagnostic(
                        Some(parent.method),
                        Some(parent.id.clone()),
                        format!("{e:#}"),
                    );
                    if crate::budget::is_memory_budget(&e) {
                        self.truncated = true;
                        budget_roots.insert(parent.module_entry);
                    }
                    if visits > 50_000_000 {
                        self.truncated = true;
                        budget_roots.insert(parent.module_entry);
                        budget_roots.extend(queue.iter().map(|&n| self.contexts[n].module_entry));
                        break;
                    }
                    continue;
                }
            };
            unsafe_modules.extend(
                proof
                    .unsafe_module_slots
                    .iter()
                    .map(|&slot| (parent.module_entry, slot)),
            );
            for &edge_n in edges.get(&parent.method).into_iter().flatten() {
                let edge = &self.creations[edge_n];
                let Some((capture, module)) = proof.captures.get(&edge.instruction_offset) else {
                    continue;
                };
                if !edge.valid_local_target
                    || !(edge.opcode == "definefunc" || edge.ownership_proven)
                {
                    // A reachable foreign/unresolved body can write the same
                    // environment. Keeping its raw edge is not a no-write proof.
                    unsafe_environments.extend(
                        capture
                            .environments()
                            .into_iter()
                            .map(|(owner, site)| (parent.module_entry, owner, site)),
                    );
                    unsafe_modules
                        .extend(module.slots.iter().map(|&slot| (parent.module_entry, slot)));
                    self.diagnostic(edge.target_method,Some(parent.id.clone()),"NEEDS_CONTEXT: reachable invalid/cross-record creation has unknown shared writes");
                    continue;
                }
                let target = edge.target_method.unwrap();
                if edge.opcode == "definefunc"
                    && !abc
                        .method(target)
                        .is_some_and(|m| matches!(m.function_kind(), 1 | 2 | 4 | 6 | 7))
                {
                    unsafe_environments.extend(
                        capture
                            .environments()
                            .into_iter()
                            .map(|(owner, site)| (parent.module_entry, owner, site)),
                    );
                    unsafe_modules
                        .extend(module.slots.iter().map(|&slot| (parent.module_entry, slot)));
                    self.diagnostic(
                        Some(target),
                        Some(parent.id.clone()),
                        "NEEDS_CONTEXT: raw function kind has unproven capture/calling protocol",
                    );
                    continue;
                }
                let cost =
                    capture.storage_cost() + module.initialized.len() + module.before_call.len();
                if parent.depth >= 16
                    || capture_cost.saturating_add(cost) > 4_000_000
                    || self.contexts.len() >= 500_000
                    || *counts.get(&target).unwrap_or(&0) >= 32
                {
                    self.truncated = true;
                    budget_roots.insert(parent.module_entry);
                    self.diagnostic(
                        Some(parent.method),
                        Some(parent.id.clone()),
                        "context_path_budget: depth/total/per-method/capture-memory limit",
                    );
                    continue;
                }
                capture_cost += cost;
                *counts.entry(target).or_default() += 1;
                let role = if edge.role == "constructor"
                    && proof.derived_classes.contains(&edge.instruction_offset)
                {
                    "derived_constructor".into()
                } else {
                    edge.role.clone()
                };
                let fact = ContextFact {
                    id: format!("{}/{}", parent.id, edge.id),
                    method: target,
                    parent_context: Some(parent.id.clone()),
                    creation_id: Some(edge.id.clone()),
                    role,
                    capture: capture.clone(),
                    creation_length: edge.length,
                    module_initialized: module.initialized.iter().copied().collect(),
                    module_initialized_before_call: module.before_call.clone(),
                    module_state_proven: true,
                    module_entry: module.entry,
                    depth: parent.depth + 1,
                };
                queue.push_back(self.contexts.len());
                self.contexts.push(fact);
            }
        }
        // A failing sibling can run later and reset a shared binding to Hole.
        // Reject its environment throughout this module's creation paths. Static
        // allocation identities deliberately over-approximate separate instances.
        if self.structural_truncated {
            budget_roots.extend(self.contexts.iter().map(|c| c.module_entry));
        }
        // A call to an unsafe sibling can precede a copy from one shared slot
        // into another environment. Without interprocedural value provenance,
        // poison the whole root component rather than certify that copied value.
        let unsafe_roots: BTreeSet<_> = unsafe_environments
            .iter()
            .map(|e| e.0)
            .chain(unsafe_modules.iter().map(|e| e.0))
            .chain(budget_roots)
            .collect();
        for context in &self.contexts {
            if unsafe_roots.contains(&context.module_entry) {
                unsafe_environments.extend(
                    context
                        .capture
                        .environments()
                        .into_iter()
                        .map(|(owner, site)| (context.module_entry, owner, site)),
                );
                unsafe_modules.extend(
                    self.modules[&context.module_entry]
                        .slots
                        .iter()
                        .map(|&slot| (context.module_entry, slot)),
                );
            }
        }
        let mut rejected = BTreeSet::<String>::new();
        for context in &mut self.contexts {
            context.module_state_proven = !unsafe_roots.contains(&context.module_entry);
            context
                .module_initialized
                .retain(|slot| !unsafe_modules.contains(&(context.module_entry, *slot)));
            context
                .module_initialized_before_call
                .retain(|slot, _| !unsafe_modules.contains(&(context.module_entry, *slot)));
            if context.capture.environments().iter().any(|&(owner, site)| {
                unsafe_environments.contains(&(context.module_entry, owner, site))
            }) || context
                .parent_context
                .as_ref()
                .is_some_and(|id| rejected.contains(id))
            {
                rejected.insert(context.id.clone());
            }
        }
        self.contexts
            .retain(|context| !rejected.contains(&context.id));
        for &(entry, slot) in &unsafe_modules {
            self.diagnostic(
                Some(entry),
                None,
                format!("NEEDS_CONTEXT: module slot {slot} may receive an unproven/internal write"),
            );
        }
        for id in rejected {
            self.diagnostic(
                None,
                Some(id),
                "NEEDS_CONTEXT: shared captured environment may receive an unproven/internal write",
            );
        }
    }
    pub fn lower_template(
        &self,
        abc: &Abc,
        isa: &Isa,
        context_id: &str,
    ) -> Result<ContextTemplate> {
        ensure!(
            fingerprint(abc)? == self.abc_binding,
            "context_abc_mismatch"
        );
        let context = self
            .contexts
            .iter()
            .find(|c| c.id == context_id)
            .context("unknown_context_id: explicit selection required")?
            .clone();
        ensure!(
            self.certified.get(context_id)
                == Some(&format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&context)?)
                )),
            "context_certificate_mismatch"
        );
        ensure!(
            context.role != "object_method",
            "NEEDS_CONTEXT: object literal assembly required for method home"
        );
        ensure!(
            context.role == "function",
            "NEEDS_CONTEXT: requires_class_assembly_or_module_assembly"
        );
        let method = abc
            .method(context.method)
            .context("context method missing")?;
        let mut module = self.modules[&context.module_entry].clone();
        module.initialized = context.module_initialized.iter().copied().collect();
        module.before_call = context.module_initialized_before_call.clone();
        let decoded = method.code.as_ref().context("no code")?.decode(isa)?;
        let lowered = crate::lower::lower_context_template(
            abc,
            method,
            &decoded,
            isa,
            &context.capture,
            &module,
        )?;
        ensure!(
            context.module_state_proven || lowered.module_origins.is_empty(),
            "NEEDS_CONTEXT: module shared-write state is unproven; a TDZ guard cannot certify a native binding after an internal reset"
        );
        let environments = context.capture.environments();
        let required_lexical = lowered
            .lexical_slots
            .iter()
            .filter(|s| environments.contains(&(s.owner_method, s.environment_offset)))
            .cloned()
            .collect();
        let required_module = lowered
            .module_origins
            .iter()
            .map(|s| s.slot)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|slot| ModuleBindingRequirement {
                record: method.class_name.clone(),
                slot,
                binding: crate::module::slot_name(slot),
                initialized_at_creation: module.initialized.contains(&slot),
                initialization_before_call_pc: module.before_call.get(&slot).copied(),
            })
            .collect();
        let runtime_length = context.creation_length.context("missing_creation_length")?;
        Ok(ContextTemplate {
            function_kind: method.function_kind(),
            arrow: matches!(method.function_kind(), 2 | 6),
            runtime_name: crate::lower::runtime_function_name(&method.name),
            runtime_length,
            lowered,
            context,
            required_lexical,
            required_module,
        })
    }
}
