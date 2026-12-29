//! Conservative VM lowering. Unsupported semantics are errors, never comments or stub calls.
mod enumeration;
mod exception;
mod iteration;
mod receiver;
mod region;
mod rest;
mod spread;
use crate::ir::visit::{Visitor, VisitorMut};
use crate::{
    abc::{Abc, Code, Method},
    cfg::{Graph, is_exit, is_jump},
    ir::{Expr, Function, FunctionFlavor, Statement, Stmt},
    isa::{Instruction, Isa, OperandKind},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

const ACC: &str = "__abc_acc";
const PC: &str = "__abc_pc";

#[derive(Clone, Debug)]
enum End {
    Done,
    Return(Option<Expr>),
    Throw(Expr),
    Goto(usize),
    Branch(Expr, usize, usize),
}
#[derive(Clone, Debug)]
struct LoweredBlock {
    statements: Vec<Statement>,
    end: End,
    offset: u32,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ClosureOrigin {
    pub creation_opcode: String,
    pub parent_method: u32,
    pub definition_offset: u32,
    pub method: u32,
    pub function_kind: u8,
    pub name: String,
    pub length: u32,
    pub environments: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ClassOrigin {
    pub parent_method: u32,
    pub definition_offset: u32,
    pub constructor: u32,
    pub derived: bool,
    pub name: String,
    pub length: u32,
    pub instance_methods: usize,
    pub static_methods: usize,
    pub environments: Vec<(u32, u32)>,
    pub self_bindings: Vec<crate::lexical::ClassSelfBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sendable: Option<crate::sendable::SendableClass>,
}

/// An invocation emitted by a verified bytecode operation. The same method
/// can appear more than once in an expanded tree, or in duplicated CFG tails.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Invocation {
    pub method: u32,
    pub pc: u32,
    pub opcode: String,
}

type Invocations = BTreeMap<(u32, u32), Invocation>;

impl Invocation {
    fn record(index: &mut Invocations, method: u32, i: &Instruction) {
        index.insert(
            (method, i.offset),
            Self {
                method,
                pc: i.offset,
                opcode: i.name.clone(),
            },
        );
    }
}

pub struct Lowered {
    /// Indexed by method and PC before any IR copy propagation or inlining.
    pub(crate) invocations: Invocations,
    pub function: Function,
    pub graph: Graph,
    pub state_machine: bool,
    pub diagnostics: Vec<String>,
    pub elided_offsets: Vec<u32>,
    pub imports: Vec<crate::ir::Import>,
    pub import_origins: Vec<crate::bindings::BindingOrigin>,
    pub lexical_slots: Vec<crate::lexical::Slot>,
    pub lexical_environments: usize,
    pub elided_lexical_offsets: Vec<u32>,
    pub literal_buffers: usize,
    pub closures: Vec<ClosureOrigin>,
    pub classes: Vec<ClassOrigin>,
    pub property_definitions: usize,
    pub module_origins: Vec<crate::module::SlotOrigin>,
    pub async_origins: Vec<crate::async_recovery::AsyncOrigin>,
    pub concurrent_origins: Vec<crate::concurrent::ConcurrentOrigin>,
    pub exception_origins: Vec<crate::exception::ExceptionOrigin>,
}

pub fn lower(abc: &Abc, method: &Method, instructions: &[Instruction]) -> Result<Lowered> {
    let isa = Isa::load()?;
    lower_with_isa(abc, method, instructions, &isa)
}

pub fn lower_with_isa(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    isa: &Isa,
) -> Result<Lowered> {
    let mut context = ClosureContext {
        isa,
        arkts: false,
        active: vec![],
        expansions: BTreeMap::new(),
        instances: 0,
        instructions: 0,
    };
    context.lower(
        abc,
        method,
        instructions,
        &crate::lexical::Capture::default(),
        None,
        crate::classes::Role::Function,
    )
}

pub(crate) fn lower_module(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    isa: &Isa,
    state: &crate::module::State,
    arkts: bool,
) -> Result<Lowered> {
    let code = method.code.as_ref().context("module code")?;
    let normalized =
        receiver::module_entry(code, instructions).context("unsupported_module_implicit")?;
    let instructions = normalized.as_ref();
    let mut context = ClosureContext {
        isa,
        arkts,
        active: vec![],
        expansions: BTreeMap::new(),
        instances: 0,
        instructions: 0,
    };
    context.lower(
        abc,
        method,
        instructions,
        &crate::lexical::Capture::default(),
        Some(state),
        crate::classes::Role::Function,
    )
}

struct ClosureContext<'a> {
    arkts: bool,
    isa: &'a Isa,
    active: Vec<u32>,
    // Distinguish many independent methods in large records from repeated
    // expansion of one shared method at different creation sites.
    expansions: BTreeMap<u32, usize>,
    instances: usize,
    instructions: usize,
}
impl ClosureContext<'_> {
    fn lower(
        &mut self,
        abc: &Abc,
        method: &Method,
        instructions: &[Instruction],
        capture: &crate::lexical::Capture,
        module_state: Option<&crate::module::State>,
        role: crate::classes::Role,
    ) -> Result<Lowered> {
        ensure!(
            !self.active.contains(&method.offset),
            "recursive_closure_expansion: method already on expansion path"
        );
        ensure!(
            self.active.len() < 16,
            "closure_expansion_limit: depth exceeded"
        );
        self.instances += 1;
        ensure!(
            self.instances <= 2048,
            "closure_expansion_limit: total instance budget exceeded"
        );
        let expansions = self.expansions.entry(method.offset).or_default();
        *expansions += 1;
        ensure!(
            *expansions < 128,
            "closure_expansion_limit: repeated method budget exceeded"
        );
        ensure!(
            self.expansions.len() <= 1024,
            "closure_expansion_limit: distinct method budget exceeded"
        );
        if !self.active.is_empty() {
            self.instructions += instructions.len();
            ensure!(
                self.instructions <= 100_000,
                "closure_expansion_limit: nested instruction budget exceeded"
            );
        }
        self.active.push(method.offset);
        let result = lower_inner(abc, method, instructions, capture, module_state, role, self);
        self.active.pop();
        result
    }
}

fn lower_inner(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    capture: &crate::lexical::Capture,
    module_state: Option<&crate::module::State>,
    role: crate::classes::Role,
    context: &mut ClosureContext<'_>,
) -> Result<Lowered> {
    abc.check_default_call_type(method)?;
    let wrapper = abc
        .method(context.active[0])
        .context("root method lookup")?;
    if wrapper.offset != method.offset {
        for i in instructions
            .iter()
            .filter(|i| matches!(i.name.as_str(), "tryldglobalbyname" | "ldglobalvar"))
        {
            let id = i
                .operands
                .iter()
                .find(|o| o.kind == OperandKind::StringId)
                .context("global name ID")?;
            let name = abc.string(abc.resolve_id(method, u32::try_from(id.value)?)?)?;
            ensure!(
                name != function_name(wrapper),
                "global binding {name:?} collides with enclosing method wrapper"
            );
        }
    }
    let code = method.code.as_ref().context("method has no code")?;
    // A standalone arrow does not have its defining lexical scope. As for
    // other snippets, admit only receiver-independent raw arguments.
    if method.function_kind() == 6 && method.offset == wrapper.offset {
        check_arrow(code, instructions)?;
    }
    ensure!(
        method.function_kind() != 7
            || context.arkts && role == crate::classes::Role::Ordinary && module_state.is_some(),
        "unsupported_concurrent_context: requires a verified ArkTS function creation"
    );
    let concurrent = crate::concurrent::normalize(abc, method, instructions)?;
    let instructions = concurrent
        .as_ref()
        .map_or(instructions, |c| c.instructions.as_slice());
    let mut concurrent_origins = Vec::new();
    let async_recovery = crate::async_recovery::normalize(
        method,
        instructions,
        context.active[0],
        role.has_new_target(),
        role.sendable(),
    )?;
    let mut async_origins = async_recovery
        .as_ref()
        .map(|r| vec![r.origin.clone()])
        .unwrap_or_default();
    let instructions = async_recovery
        .as_ref()
        .map_or(instructions, |r| r.instructions.as_slice());
    if !context.arkts
        && let Some(i) = instructions
            .iter()
            .find(|i| i.name == crate::sendable::DEFINE)
    {
        bail!(
            "unsupported_sendable_class: {} at 0x{:x}: shared-class recovery requires a complete ArkTS module",
            i.name,
            i.offset
        );
    }

    ensure!(
        code.num_args >= 3,
        "unsupported calling convention: fewer than three implicit arguments"
    );
    ensure!(
        code.num_vregs
            .checked_add(code.num_args)
            .is_some_and(|n| n <= 65536),
        "excessive register count"
    );
    let checked = if let Some(recovery) = &async_recovery {
        crate::exception::CheckedCode {
            layout: recovery.layout.clone(),
            instructions: std::borrow::Cow::Borrowed(instructions),
            removed: vec![],
        }
    } else if !code.tries.is_empty() && role.derived() {
        crate::classes::constructor_instructions(code, instructions)?
    } else {
        crate::exception::ExceptionLayout::checked(code, instructions)?
    };
    let layout = checked.layout;
    let mut normalized = checked.instructions;
    let mut shared_bindings =
        if context.arkts && module_state.is_some_and(|s| s.entry == method.offset) {
            crate::sendable::module_bindings(code, &mut normalized)
                .context("unsupported_sendable_class: module environment")?
        } else {
            BTreeMap::new()
        };
    let mut static_classes = if context.arkts
        && module_state.is_some_and(|s| s.entry == method.offset)
    {
        crate::sendable::initializer::recover(abc, method, context.isa, &layout, &mut normalized)
            .context("unsupported_sendable_class: static initialization")?
    } else {
        BTreeMap::new()
    };
    let instructions = normalized.as_ref();
    let graph = Graph::build_with_layout(instructions, &layout).context("invalid_control_flow")?;
    let receiver = receiver::reused_by_local(method, code, instructions, role);
    let rest = rest::verify(
        code,
        instructions,
        &layout,
        module_state.is_some_and(|s| s.entry == method.offset),
    )?;
    let iterations = crate::iteration::Iterations::verify(abc, method, code, &normalized, &layout)?;
    let enumeration = enumeration::Enumeration::verify(code, instructions, &layout)?;
    let completions =
        crate::completion::Completions::verify(code, &normalized, &layout, Some(&iterations));
    if !completions.is_empty() {
        completions.normalize(normalized.to_mut());
    }
    let instructions = normalized.as_ref();
    crate::dynamic_import::verify(instructions, &graph)?;
    // Class and lexical protocol errors take precedence over downstream
    // binding errors (e.g. malformed super operands decoded as a literal ID).
    // A failed binding pass can never reach emission.
    let recovered_bindings =
        crate::bindings::recover_with_layout(abc, method, instructions, &layout, role.sendable());
    let object_sites = recovered_bindings
        .as_ref()
        .map(|(_, methods)| methods.keys().copied().collect())
        .unwrap_or_default();
    let mut class_recovery = crate::classes::recover(
        abc,
        method,
        code,
        instructions,
        &graph,
        role,
        capture,
        &object_sites,
        &iterations,
    )?;
    iterations.hide_completion_sentinels(&mut class_recovery.instructions);
    let mut dead_copies = dead_hidden_copies(code, instructions)?;
    dead_copies.extend(rest.elided);
    let scopes = iterations.scopes(instructions, &layout);
    let renewals = crate::lexical::Renewals::verify(code, instructions, &layout, &object_sites);
    let mut lexical = crate::lexical::recover_with_capture_layout(
        abc,
        method,
        &class_recovery.instructions,
        capture,
        &object_sites,
        crate::lexical::Control {
            graph: &graph,
            layout: &layout,
            scopes: &scopes,
            renewals: &renewals,
        },
    )?;
    lexical.certify_receiver(
        method.offset,
        class_recovery.captured_receiver,
        class_recovery.home_receiver,
        &class_recovery.deferred_arrows,
    )?;
    let (mut bindings, mut object_methods) = recovered_bindings?;
    let spreads = spread::recover(abc, method, instructions, &layout, role, &bindings)?;
    let properties = crate::properties::recover_with_buffers(
        abc,
        method,
        instructions,
        &graph,
        Some(&bindings),
        &spreads.verified_sites,
    )?;
    let mut property_definitions = properties.definitions;
    let mut module_bindings = module_state
        .map(|state| {
            crate::module::recover(method, instructions, &graph, state, &object_sites, &layout)
        })
        .transpose()?
        .unwrap_or_default();
    let mut closures = Vec::new();
    let mut classes = Vec::new();
    let mut exception_origins = Vec::new();
    let mut invocations = Invocations::new();
    let mut blocks = Vec::new();
    let mut diagnostics = BTreeSet::new();
    if !completions.is_empty() {
        diagnostics.insert("Cleanup preserves serialized handler coverage and rethrow priority. Inlined cleanup on an early return can itself be protected and execute again if it throws.".into());
    }
    if spreads.uses_append {
        diagnostics.insert("Consecutive spreads append own elements using the standard Object.defineProperty and Object.setPrototypeOf intrinsics.".into());
    }
    if spreads.uses_apply {
        diagnostics.insert("Spread calls require standard Reflect.apply and Reflect.construct on the already materialized argument array.".into());
    }
    if property_definitions != 0 || !bindings.accessors.is_empty() {
        diagnostics.insert("Property definitions use standard Object/Reflect intrinsics and Symbol.prototype.description; they must not be replaced by application code.".into());
    }
    if !bindings.imports.is_empty() {
        diagnostics.insert(if module_state.is_some() {
            "Module imports preserve serialized requests and live bindings; link with the original dependency graph using compatible dependency modules."
        } else {
            "Imports preserve serialized module requests and live bindings; link with the original dependency graph/Ark loader. This fragment does not restore module initialization or side-effect-only imports."
        }.into());
    }
    for block in &graph.blocks {
        let mut statements = Vec::new();
        for pos in block.instructions.clone() {
            let ins = &instructions[pos];
            if dead_copies.contains(&ins.offset)
                || iterations.contains(ins.offset)
                || enumeration.as_ref().is_some_and(|e| e.contains(ins.offset))
            {
                continue;
            }
            if let Some(&(owner, exceptional)) = completions.stores.get(&ins.offset) {
                statements.push(Statement::at(
                    ins.offset,
                    Stmt::Assign {
                        target: Expr::name(format!("__abc_pending_{owner:x}")),
                        value: Expr::Bool(exceptional),
                    },
                ));
            }
            if let Some(owner) = completions.tests.get(&ins.offset) {
                statements.push(Statement::at(
                    ins.offset,
                    Stmt::Assign {
                        target: Expr::name(ACC),
                        value: Expr::name(format!("__abc_pending_{owner:x}")),
                    },
                ));
                continue;
            }
            if matches!(
                ins.name.as_str(),
                "defineclasswithbuffer" | crate::sendable::DEFINE
            ) {
                let shared_error = || {
                    format!(
                        "unsupported_sendable_class: shared-class definition at 0x{:x}",
                        ins.offset
                    )
                };
                let mut shared = if let Some(class) = static_classes.remove(&ins.offset) {
                    Some(class)
                } else if ins.name == crate::sendable::DEFINE {
                    Some(crate::sendable::decode(abc, method, ins).with_context(shared_error)?)
                } else {
                    None
                };
                let definition = if let Some(shared) = &mut shared {
                    shared.binding = shared_bindings.remove(&ins.offset);
                    shared.source_definition().with_context(shared_error)?
                } else {
                    crate::classes::parse(abc, method, ins)?
                };
                let derived = lexical.derived_classes.contains(&ins.offset);
                if derived && let Some(shared) = &mut shared {
                    shared
                        .prove_base(&instructions[block.instructions.start..pos])
                        .with_context(shared_error)?;
                }
                let heritage = if derived {
                    Some(Box::new(reg_in_role(
                        code,
                        ins.operands
                            .last()
                            .context("class heritage register")?
                            .value,
                        role,
                    )?))
                } else {
                    None
                };
                let (captured, self_bindings) = if shared.is_some() {
                    (crate::lexical::Capture::default(), vec![])
                } else {
                    lexical
                        .captures
                        .get(&ins.offset)
                        .context("unreachable_class: no lexical entry state")?
                        .for_class(method, &class_recovery.instructions, &graph, ins.offset)
                };
                let mut functions = Vec::new();
                let mut names = Vec::new();
                let mut uses_shared_self = false;
                for (index, child_id) in std::iter::once(definition.constructor)
                    .chain(definition.members.iter().map(|m| m.method))
                    .enumerate()
                {
                    let child = abc
                        .method(child_id)
                        .context("invalid_class_method: not a local method")?;
                    ensure!(
                        child.class_name == method.class_name,
                        "unsupported_cross_record_class: different module record"
                    );
                    ensure!(
                        if index == 0 {
                            matches!(child.function_kind(), 0 | 1)
                        } else {
                            matches!(child.function_kind(), 0 | 4)
                        },
                        "unsupported_class_function_kind: {}",
                        child.function_kind()
                    );
                    let child_code = child.code.as_ref().context("class method has no code")?;
                    let decoded = child_code
                        .decode(context.isa)
                        .context("class_decode_failed")?;
                    if let Some(shared) = &shared {
                        uses_shared_self |= decoded.iter().any(|i| i.name == crate::sendable::SELF);
                        shared
                            .validate_body(
                                abc,
                                child,
                                &decoded,
                                index.checked_sub(1).map(|i| &definition.members[i]),
                            )
                            .with_context(shared_error)?;
                    }
                    let nested = context
                        .lower(
                            abc,
                            child,
                            &decoded,
                            &captured,
                            module_bindings.children.get(&ins.offset),
                            if shared.is_some() && index == 0 && derived {
                                crate::classes::Role::SendableDerivedConstructor(
                                    definition.constructor,
                                )
                            } else if shared.is_some() {
                                crate::classes::Role::SendableMember(definition.constructor)
                            } else if index == 0 {
                                if derived {
                                    crate::classes::Role::DerivedConstructor
                                } else {
                                    crate::classes::Role::Constructor
                                }
                            } else {
                                crate::classes::Role::Method
                            },
                        )
                        .with_context(|| {
                            format!("class_body at 0x{:x} -> 0x{child_id:x}", ins.offset)
                        })?;
                    names.push(runtime_function_name(&child.name));
                    let literal_length = if let Some(class) = &shared {
                        let length = index
                            .checked_sub(1)
                            .map_or(class.length, |idx| class.members[idx].length);
                        let fixed =
                            nested.function.params.len() - usize::from(nested.function.has_rest);
                        ensure!(
                            length as usize <= fixed,
                            "unsupported_sendable_class: method length exceeds fixed parameter count"
                        );
                        (length as usize != fixed).then_some(length)
                    } else {
                        None
                    };
                    functions.push(crate::ir::ClassFunction {
                        literal_length,
                        flavor: nested.function.flavor,
                        has_rest: nested.function.has_rest,
                        params: nested.function.params,
                        body: nested.function.body,
                    });
                    closures.extend(nested.closures);
                    invocations.extend(nested.invocations);
                    classes.extend(nested.classes);
                    exception_origins.extend(nested.exception_origins);
                    async_origins.extend(nested.async_origins);
                    concurrent_origins.extend(nested.concurrent_origins);
                    property_definitions += nested.property_definitions;
                    module_bindings.origins.extend(nested.module_origins);
                    for import in nested.imports {
                        if let Some(existing) =
                            bindings.imports.iter().find(|i| i.local == import.local)
                        {
                            ensure!(
                                existing == &import,
                                "conflicting_class_import: {}",
                                import.local
                            );
                        } else {
                            bindings.imports.push(import);
                        }
                    }
                    bindings.origins.extend(nested.import_origins);
                    bindings.literal_buffers += nested.literal_buffers;
                    lexical.slots.extend(nested.lexical_slots);
                    lexical.environment_count += nested.lexical_environments;
                    diagnostics.extend(nested.diagnostics);
                }
                ensure!(
                    uses_shared_self || shared.as_ref().is_none_or(|s| s.binding.is_none()),
                    "unsupported_sendable_class: shared slot has no verified class-name read"
                );
                let constructor = functions.remove(0);
                let constructor_name = names.remove(0);
                let mut member_overrides = Vec::new();
                let mut methods = Vec::new();
                for ((member, function), name) in
                    definition.members.iter().zip(functions).zip(names)
                {
                    // Ordinary function templates can override the name or length.
                    // Shared methods have already been proved exact and immutable.
                    if shared.is_none()
                        && (name != member.key
                            || member.length as usize
                                != function.params.len() - usize::from(function.has_rest))
                    {
                        member_overrides.push(crate::ir::MethodDescriptor {
                            member_index: methods.len(),
                            name,
                            length: member.length,
                        });
                    }
                    methods.push(crate::ir::ClassMethod {
                        key: member.key.clone(),
                        is_static: member.is_static,
                        function,
                    });
                }
                let class = Expr::Class {
                    sendable_name: shared.as_ref().map(|class| class.name.clone()),
                    sendable_fields: shared
                        .as_ref()
                        .map(|c| c.fields.clone())
                        .unwrap_or_default(),
                    heritage,
                    constructor,
                    methods,
                };
                let value = if let Some(layout) = &shared {
                    if layout
                        .fields
                        .iter()
                        .any(|f| f.type_mask & crate::sendable::GENERIC != 0)
                    {
                        diagnostics.insert("Shared generic field types use the synthetic __abc_SharedType parameter. Only the runtime type category is known.".into());
                    }
                    diagnostics.insert("Sendable classes require the Ark compiler and runtime with support for the constructor's use sendable directive and shared imports.".into());
                    class
                } else {
                    diagnostics.insert("Class name/length descriptors assume standard Object.defineProperties and Object.setPrototypeOf intrinsics are unmodified. Ordinary classes and methods retain native construction and prototype semantics.".into());
                    Expr::FunctionObject {
                        value: Box::new(class),
                        name: constructor_name.clone(),
                        length: definition.length,
                        member_overrides,
                    }
                };
                classes.push(ClassOrigin {
                    parent_method: method.offset,
                    definition_offset: ins.offset,
                    constructor: definition.constructor,
                    derived,
                    name: constructor_name,
                    length: definition.length,
                    instance_methods: definition.members.iter().filter(|m| !m.is_static).count(),
                    static_methods: definition.members.iter().filter(|m| m.is_static).count(),
                    environments: captured.environments(),
                    self_bindings,
                    sendable: shared,
                });
                statements.push(Statement::at(
                    ins.offset,
                    Stmt::Assign {
                        target: Expr::name(ACC),
                        value,
                    },
                ));
                continue;
            }
            let literal = object_methods.remove(&ins.offset);
            if literal.is_some() || matches!(ins.name.as_str(), "definefunc" | "definemethod") {
                let is_method = literal.is_some() || ins.name == "definemethod";
                // All methods in a literal close over the state at the allocation PC.
                let mut lower_child = |child_id: u32,
                                       length: u32,
                                       key: Option<&str>|
                 -> Result<Expr> {
                    let child = abc
                        .method(child_id)
                        .context("invalid_closure_method: method ID is not a local method")?;
                    ensure!(
                        child.class_name == method.class_name,
                        "unsupported_cross_record_closure: different module record"
                    );
                    let kind = child.function_kind();
                    ensure!(
                        if is_method {
                            matches!(kind, 0 | 4)
                        } else {
                            matches!(kind, 1 | 2 | 4 | 6 | 7)
                        },
                        "unsupported_closure_kind: {kind} for {}",
                        ins.name
                    );
                    let child_code = child.code.as_ref().context("closure method has no code")?;
                    let decoded = child_code
                        .decode(context.isa)
                        .context("closure_decode_failed")?;
                    if matches!(kind, 2 | 6) {
                        check_arrow(child_code, &decoded)?;
                    }
                    let captured = lexical
                        .captures
                        .get(&ins.offset)
                        .context("unreachable_closure: no lexical entry state")?;
                    let nested = context
                        .lower(
                            abc,
                            child,
                            &decoded,
                            captured,
                            module_bindings.children.get(&ins.offset),
                            if key.is_some() {
                                crate::classes::Role::Method
                            } else if ins.name == "definemethod"
                                && class_recovery.class_homes.contains(&ins.offset)
                            {
                                crate::classes::Role::InstalledMethod(child_id)
                            } else if !is_method && matches!(kind, 1 | 4 | 7) {
                                crate::classes::Role::Ordinary
                            } else {
                                role.for_child(method.offset, matches!(kind, 2 | 6))
                            },
                        )
                        .with_context(|| {
                            format!("closure_body at 0x{:x} -> 0x{child_id:x}", ins.offset)
                        })?;
                    let name = runtime_function_name(&child.name);
                    if let Some(key) = key {
                        ensure!(
                            name == key,
                            "unsupported_object_method_name: serialized function name differs from its key"
                        );
                        let fixed = nested
                            .function
                            .params
                            .len()
                            .saturating_sub(usize::from(nested.function.has_rest));
                        ensure!(
                            length as usize <= fixed,
                            "invalid_object_method_length: exceeds fixed parameter count"
                        );
                    }
                    closures.push(ClosureOrigin {
                        creation_opcode: ins.name.clone(),
                        parent_method: method.offset,
                        definition_offset: ins.offset,
                        method: child_id,
                        function_kind: kind,
                        name: name.clone(),
                        length,
                        environments: captured.environments(),
                    });
                    closures.extend(nested.closures);
                    invocations.extend(nested.invocations);
                    classes.extend(nested.classes);
                    exception_origins.extend(nested.exception_origins);
                    async_origins.extend(nested.async_origins);
                    concurrent_origins.extend(nested.concurrent_origins);
                    property_definitions += nested.property_definitions;
                    module_bindings.origins.extend(nested.module_origins);
                    for import in nested.imports {
                        if let Some(existing) =
                            bindings.imports.iter().find(|i| i.local == import.local)
                        {
                            ensure!(
                                existing == &import,
                                "conflicting_closure_import: {}",
                                import.local
                            );
                        } else {
                            bindings.imports.push(import);
                        }
                    }
                    bindings.origins.extend(nested.import_origins);
                    bindings.literal_buffers += nested.literal_buffers;
                    lexical.slots.extend(nested.lexical_slots);
                    lexical.environment_count += nested.lexical_environments;
                    diagnostics.extend(nested.diagnostics);
                    diagnostics.insert("Nested function name/length descriptors assume standard Object.defineProperties and Object.setPrototypeOf intrinsics are unmodified. Captures use shared owner bindings; source scope names are not yet restored.".into());
                    let function = if is_method {
                        Expr::Method {
                            literal_length: key.map(|_| length),
                            flavor: nested.function.flavor,
                            has_rest: nested.function.has_rest,
                            params: nested.function.params,
                            body: nested.function.body,
                        }
                    } else {
                        Expr::Closure {
                            flavor: nested.function.flavor,
                            has_rest: nested.function.has_rest,
                            params: nested.function.params,
                            body: nested.function.body,
                            arrow: matches!(kind, 2 | 6),
                        }
                    };
                    if key.is_some() {
                        return Ok(function);
                    }
                    let function = Expr::FunctionObject {
                        value: Box::new(function),
                        name,
                        length,
                        member_overrides: vec![],
                    };
                    if ins.name == "definemethod"
                        && class_recovery.class_homes.contains(&ins.offset)
                    {
                        let home = crate::classes::Role::InstalledMethod(child_id)
                            .installed_home()
                            .unwrap();
                        let mut uses = UsesHome(&home, false);
                        uses.visit_expr(&function);
                        if uses.1 {
                            diagnostics.insert("Methods installed after class creation use standard Reflect.get, Reflect.set and Object.getPrototypeOf to preserve the live super base and receiver.".into());
                            // A parameter creates a fresh binding even in a
                            // loop. Later writes to ACC cannot rebind it.
                            return Ok(Expr::call(
                                Expr::Closure {
                                    flavor: FunctionFlavor::Sync,
                                    arrow: true,
                                    params: vec![home],
                                    has_rest: false,
                                    body: vec![Statement::synthetic(Stmt::Return(Some(function)))],
                                },
                                vec![Expr::name(ACC)],
                            ));
                        }
                    }
                    Ok(function)
                };
                let value = if let Some(entries) = literal {
                    crate::bindings::assemble(entries, |id, length, key| {
                        lower_child(id, length, Some(key))
                    })?
                } else {
                    let id = ins
                        .operands
                        .iter()
                        .find(|o| o.kind == OperandKind::MethodId)
                        .context("definefunc method ID")?;
                    let child_id = abc.resolve_id(method, u32::try_from(id.value)?)?;
                    let length =
                        u32::try_from(ins.operands.last().context("definefunc length")?.value)?;
                    lower_child(child_id, length, None)?
                };
                statements.extend(bindings.assign(ins.offset, value));
                continue;
            }
            if let Some(items) = class_recovery
                .overrides
                .get(&ins.offset)
                .or_else(|| lexical.overrides.get(&ins.offset))
                .or_else(|| bindings.overrides.get(&ins.offset))
                .or_else(|| spreads.overrides.get(&ins.offset))
                .or_else(|| properties.overrides.get(&ins.offset))
                .or_else(|| module_bindings.overrides.get(&ins.offset))
            {
                if matches!(ins.name.as_str(), "apply" | "newobjapply") {
                    Invocation::record(&mut invocations, method.offset, ins);
                }
                statements.extend(items.clone());
                continue;
            }
            if receiver && crate::flow::writes_register(ins, i64::from(code.num_vregs) + 2) {
                let value = if ins.name == "sta" {
                    Expr::name(ACC)
                } else {
                    reg_in_role(code, ins.operand(1)?, role)?
                };
                statements.push(Statement::at(
                    ins.offset,
                    Stmt::Assign {
                        target: Expr::name(receiver::LOCAL),
                        value,
                    },
                ));
                continue;
            }
            if !is_jump(&ins.name) && !is_exit(&ins.name) {
                let mut items = lower_instruction(
                    abc,
                    method,
                    code,
                    ins,
                    role,
                    &mut diagnostics,
                    &mut invocations,
                )
                .with_context(|| {
                    format!(
                        "unsupported_instruction: {} at 0x{:x}",
                        ins.name, ins.offset
                    )
                })?;
                statements.append(&mut items);
            }
        }
        let last = &instructions[block.instructions.end - 1];
        let end = match last.name.as_str() {
            "return" => End::Return(Some(Expr::name(ACC))),
            "returnundefined" => End::Return(None),
            "throw" => End::Throw(Expr::name(ACC)),
            "jmp" => End::Goto(block.successors[0]),
            x if is_jump(x) => End::Branch(
                branch_condition(last)?,
                block.successors[0],
                block.successors[1],
            ),
            _ => End::Goto(block.successors[0]),
        };
        blocks.push(LoweredBlock {
            statements,
            end,
            offset: last.offset,
        });
    }
    let (mut declarations, scoped) = lexical.declarations_by_scope(method.offset, &scopes);
    let mut heads = lexical.install_renewals(method.offset, &renewals, &mut declarations)?;
    if !heads.is_empty() {
        for (block, lowered) in graph.blocks.iter().zip(&mut blocks) {
            if let Some(mut locals) = heads.remove(&block.offset) {
                locals.append(&mut lowered.statements);
                lowered.statements = locals;
            }
        }
        ensure!(
            heads.is_empty(),
            "unsupported_loop_capture: missing counted header"
        );
    }
    let mut state_machine = false;
    let enumerating = enumeration.is_some();
    let (pcs, source_layout) = if let Some(enumeration) = enumeration {
        let pcs = enumeration.contract(code, &graph, &mut blocks)?;
        (pcs, &iterations.outer)
    } else if iterations.is_empty() {
        (graph.blocks.iter().map(|b| b.offset).collect(), &layout)
    } else {
        let pcs = iterations
            .contract(
                code,
                &graph,
                &mut blocks,
                method.offset,
                &mut exception_origins,
                scoped,
            )
            .context("unsupported_iterator_protocol")?;
        (pcs, &iterations.outer)
    };
    let mut body = if !source_layout.regions.is_empty() {
        let (body, origins) = exception::structure(
            &blocks,
            &pcs,
            &graph.throw_sites,
            source_layout,
            method.offset,
            &completions.cleanups,
        )?;
        exception_origins.extend(origins);
        body
    } else {
        match if enumerating {
            region::structure(&blocks)
        } else {
            structure(&blocks)
        } {
            Some(body) => body,
            None => {
                state_machine = true;
                diagnostics.insert("Ordinary control flow is represented by a while/switch state machine; this is executable JS, not recovered source-level loop syntax.".into());
                state_machine_body(&blocks, &pcs)
            }
        }
    };
    // The entire method must first pass lowering, even for bytecode unreachable from entry.
    ensure!(
        shared_bindings.is_empty() && static_classes.is_empty(),
        "unsupported_sendable_class: unreachable class binding"
    );
    // Fold only adjacent accumulator assignments, preserving all non-pure operations.
    if layout.regions.is_empty() {
        simplify(&mut body);
    }
    if receiver {
        receiver::rewrite(&mut body);
    }
    let mut names = BTreeSet::new();
    LocalNames(&mut names).visit_body(&body);
    for name in names {
        if name == ACC
            || name.starts_with("__abc_unpack_")
            || name.starts_with("__abc_v")
            || name.starts_with("__abc_pending_")
        {
            declarations.push(Statement::synthetic(Stmt::Let { name, value: None }));
        }
    }
    if receiver {
        declarations.push(Statement::synthetic(Stmt::Let {
            name: receiver::LOCAL.into(),
            value: Some(Expr::This),
        }));
    }
    declarations.extend(body);
    if let Some(verified) = &concurrent {
        let outside = capture.environments().into_iter().collect::<BTreeSet<_>>();
        ensure!(
            module_bindings.origins.is_empty()
                && concurrent_origins.is_empty()
                && lexical
                    .slots
                    .iter()
                    .all(|s| !outside.contains(&(s.owner_method, s.environment_offset))),
            "unsupported_concurrent_capture: only local bindings and module imports are supported"
        );
        ensure!(
            bindings
                .imports
                .iter()
                .map(|i| i.module_request_index)
                .collect::<BTreeSet<_>>()
                == verified.origin.module_requests,
            "unsupported_concurrent_requests: dependency set differs from verified imports"
        );
        dead_copies.extend(&verified.removed);
        concurrent_origins.push(verified.origin.clone());
        diagnostics.insert("Concurrent functions require Ark's native use concurrent directive, module dependencies and result callback.".into());
    }
    SetOwner(method.offset).visit_body(&mut declarations);
    Ok(Lowered {
        invocations,
        function: Function {
            flavor: match (method.function_kind() == 7, async_recovery.is_some()) {
                (false, false) => FunctionFlavor::Sync,
                (false, true) => FunctionFlavor::Async,
                (true, false) => FunctionFlavor::Concurrent,
                (true, true) => FunctionFlavor::AsyncConcurrent,
            },
            name: function_name(method),
            has_rest: rest.present,
            params: (0..code.num_args - 3).map(|n| format!("arg{n}")).collect(),
            body: declarations,
        },
        graph,
        state_machine,
        diagnostics: diagnostics.into_iter().collect(),
        elided_offsets: dead_copies
            .into_iter()
            .chain(checked.removed)
            .chain(
                async_recovery
                    .iter()
                    .flat_map(|r| r.origin.removed_offsets.iter().copied()),
            )
            .chain(
                class_recovery
                    .overrides
                    .iter()
                    .filter(|(_, statements)| statements.is_empty())
                    .map(|(&offset, _)| offset),
            )
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        imports: bindings.imports,
        import_origins: bindings.origins,
        lexical_slots: lexical.slots,
        lexical_environments: lexical.environment_count,
        elided_lexical_offsets: lexical
            .overrides
            .iter()
            .filter(|(_, statements)| statements.is_empty())
            .map(|(&offset, _)| offset)
            .collect(),
        literal_buffers: bindings.literal_buffers,
        closures,
        classes,
        property_definitions,
        module_origins: module_bindings.origins,
        exception_origins,
        async_origins,
        concurrent_origins,
    })
}

/// Runtime MethodLiteral strips the compiler envelope and trailing record suffix.
pub(crate) fn runtime_function_name(raw: &str) -> String {
    if raw.starts_with('#') {
        let name = raw.rsplit('#').next().unwrap_or("");
        name.rsplit_once('^').map_or(name, |(name, _)| name).into()
    } else {
        raw.into()
    }
}

fn check_arrow(code: &Code, instructions: &[Instruction]) -> Result<()> {
    check_hidden(code, instructions, Hidden::Arrow)
}

enum Hidden {
    Arrow,
    Module { receiver_reused: bool },
}

fn check_hidden(code: &Code, instructions: &[Instruction], scope: Hidden) -> Result<()> {
    let dead = dead_hidden_copies(code, instructions)?;
    // Arrow receivers/new.target/arguments are carried through lexical captures by
    // Ark's compiler. Do not substitute the defining JS function's hidden values.
    for i in instructions.iter().filter(|i| !dead.contains(&i.offset)) {
        ensure!(
            !i.name.starts_with("ldthis")
                && !i.name.starts_with("stthis")
                && i.name != "getunmappedargs",
            "unsupported_arrow_implicit: {}",
            i.name
        );
        for operand in &i.operands {
            if operand.kind == OperandKind::Register {
                ensure!(
                    operand.value < i64::from(code.num_vregs)
                        || operand.value >= i64::from(code.num_vregs + 3)
                        || operand.value == i64::from(code.num_vregs + 2)
                            && match scope {
                                // The O0 prologue snapshots the module receiver.
                                Hidden::Module {
                                    receiver_reused: false,
                                } =>
                                    i.name == "mov"
                                        && (0..i64::from(code.num_vregs)).contains(&i.operand(0)?),
                                Hidden::Module {
                                    receiver_reused: true,
                                } => matches!(i.name.as_str(), "lda" | "sta" | "mov"),
                                Hidden::Arrow => false,
                            },
                    "unsupported_arrow_implicit: hidden register"
                );
            }
        }
        if i.name.contains("range") {
            let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
            ensure!(
                matches!(name, "callrange" | "callthisrange" | "newobjrange"),
                "unsupported_arrow_implicit: unknown register range"
            );
            let range = crate::flow::register_range(
                i,
                i64::from(code.num_vregs) + i64::from(code.num_args),
            )?
            .context("arrow register range")?;
            ensure!(
                range.end <= i64::from(code.num_vregs)
                    || range.start >= i64::from(code.num_vregs + 3),
                "unsupported_arrow_implicit: range reads hidden register"
            );
        }
    }
    Ok(())
}

/// The compiler often copies FunctionObject/NewTarget into locals that are never read.
/// Such register copies are effect-free even when their values cannot be expressed in JS.
/// This deliberately uses whole-method reads (not reachability or optimistic liveness).
/// Unknown instructions still fail lowering; unknown register ranges disable this pass.
fn dead_hidden_copies(code: &Code, instructions: &[Instruction]) -> Result<BTreeSet<u32>> {
    let mut reads = BTreeSet::new();
    for i in instructions {
        let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
        for (index, operand) in i.operands.iter().enumerate() {
            if matches!(operand.kind, OperandKind::Register)
                && !(index == 0 && matches!(name, "mov" | "sta"))
            {
                reads.insert(operand.value);
            }
        }
        if name.contains("range") {
            if !matches!(
                name,
                "callrange" | "callthisrange" | "newobjrange" | "supercallthisrange"
            ) {
                return Ok(BTreeSet::new());
            }
            if let Some(range) = crate::flow::register_range(
                i,
                i64::from(code.num_vregs) + i64::from(code.num_args),
            )? {
                reads.extend(range);
            }
        }
    }
    let mut dead = BTreeSet::new();
    for i in instructions {
        if i.name == "mov" {
            let target = i.operand(0)?;
            let source = i.operand(1)?;
            if target >= 0
                && target < i64::from(code.num_vregs)
                && (source == i64::from(code.num_vregs)
                    || source == i64::from(code.num_vregs + 1)
                    || source == i64::from(code.num_vregs + 2))
                && !reads.contains(&target)
            {
                dead.insert(i.offset);
            }
        }
    }
    Ok(dead)
}

pub fn function_name(method: &Method) -> String {
    let raw = method
        .name
        .rsplit('#')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("anonymous");
    let text: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '$' {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    format!("fn_{text}_{:x}", method.offset)
}

fn reg(code: &Code, n: i64) -> Result<Expr> {
    let n = u32::try_from(n)?;
    ensure!(
        n < code.num_vregs + code.num_args,
        "register {n} out of bounds"
    );
    Ok(if n < code.num_vregs {
        Expr::name(format!("__abc_v{n}"))
    } else {
        match n - code.num_vregs {
            0 | 1 => bail!("implicit FunctionObject/NewTarget requires function-kind recovery"),
            2 => Expr::This,
            n => Expr::name(format!("arg{}", n - 3)),
        }
    })
}

fn reg_in_role(code: &Code, n: i64, role: crate::classes::Role) -> Result<Expr> {
    if role.has_new_target() && n == i64::from(code.num_vregs + 1) {
        return Ok(Expr::NewTarget);
    }
    reg(code, n)
}

fn lower_instruction(
    abc: &Abc,
    m: &Method,
    c: &Code,
    i: &Instruction,
    role: crate::classes::Role,
    diagnostics: &mut BTreeSet<String>,
    invocations: &mut Invocations,
) -> Result<Vec<Statement>> {
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    let acc = || Expr::name(ACC);
    let reg = |c: &Code, n| reg_in_role(c, n, role);
    let v = |index: usize| reg(c, i.operand(index)?);
    let string = || -> Result<String> {
        let o = i
            .operands
            .iter()
            .find(|o| matches!(o.kind, OperandKind::StringId))
            .context("missing string id")?;
        abc.string(abc.resolve_id(m, u32::try_from(o.value)?)?)
    };
    let assign = |value| {
        vec![Statement::at(
            i.offset,
            Stmt::Assign {
                target: acc(),
                value,
            },
        )]
    };
    let store = |target, value| vec![Statement::at(i.offset, Stmt::Assign { target, value })];
    let super_property = |key: Expr| match role.installed_home() {
        Some(home) => Expr::SuperProperty {
            home: Box::new(Expr::name(home)),
            key: Box::new(key),
            receiver: Box::new(Expr::This),
        },
        None => Expr::property(Expr::Super, key),
    };
    let binary = match name {
        "add2" => Some("+"),
        "sub2" => Some("-"),
        "mul2" => Some("*"),
        "div2" => Some("/"),
        "mod2" => Some("%"),
        "eq" => Some("=="),
        "noteq" => Some("!="),
        "less" => Some("<"),
        "lesseq" => Some("<="),
        "greater" => Some(">"),
        "greatereq" => Some(">="),
        "shl2" => Some("<<"),
        "shr2" => Some(">>>"),
        "ashr2" => Some(">>"),
        "and2" => Some("&"),
        "or2" => Some("|"),
        "xor2" => Some("^"),
        "exp" => Some("**"),
        "isin" => Some("in"),
        "instanceof" => Some("instanceof"),
        "stricteq" => Some("==="),
        "strictnoteq" => Some("!=="),
        _ => None,
    };
    if let Some(op) = binary {
        return Ok(assign(Expr::binary(op, v(1)?, acc())));
    }
    Ok(match name {
        "nop" => vec![],
        crate::sendable::SELF => {
            let (crate::classes::Role::SendableMember(id)
            | crate::classes::Role::SendableDerivedConstructor(id)) = role
            else {
                bail!("unsupported_sendable_class: missing class identity");
            };
            ensure!(
                i.operand(0)? == 0,
                "unsupported_sendable_class: nested class identity"
            );
            let constructor = abc.method(id).context("missing shared constructor")?;
            assign(Expr::name(runtime_function_name(&constructor.name)))
        }
        "ldglobal" => {
            diagnostics.insert(
                "The original realm's globalThis binding must still refer to its global object."
                    .into(),
            );
            assign(Expr::GlobalObject)
        }
        "ldundefined" => assign(Expr::Undefined),
        "ldnull" => assign(Expr::Null),
        "ldtrue" => assign(Expr::Bool(true)),
        "ldfalse" => assign(Expr::Bool(false)),
        "ldnan" => assign(Expr::binary("/", Expr::Number(0.0), Expr::Number(0.0))),
        "ldinfinity" => assign(Expr::binary("/", Expr::Number(1.0), Expr::Number(0.0))),
        "ldai" => assign(Expr::Number(i.operand(0)? as f64)),
        "fldai" => assign(Expr::Number(f64::from_bits(i.operand(0)? as u64))),
        "ldbigint" => assign(Expr::BigInt(crate::ir::BigIntLiteral::parse(&string()?)?)),
        "lda.str" => assign(Expr::String(string()?)),
        "lda" => assign(v(0)?),
        "async.await" => assign(Expr::Await(Box::new(acc()))),
        "dynamicimport" => {
            diagnostics.insert("Dynamic imports preserve their original string requests; resolution requires the original module context and a compatible host loader.".into());
            assign(Expr::DynamicImport(Box::new(acc())))
        }
        "sta" => {
            let target = v(0)?;
            ensure!(
                matches!(target, Expr::Name(_)),
                "cannot assign implicit this"
            );
            store(target, acc())
        }
        "mov" => {
            let target = v(0)?;
            ensure!(
                matches!(target, Expr::Name(_)),
                "cannot assign implicit this"
            );
            store(target, v(1)?)
        }
        "ldthis" => assign(Expr::This),
        "ldsuperbyname" => assign(super_property(Expr::String(string()?))),
        "ldsuperbyvalue" => assign(super_property(acc())),
        "stsuperbyname" => store(super_property(Expr::String(string()?)), acc()),
        "stsuperbyvalue" => store(super_property(v(2)?), acc()),
        "supercallthisrange" => {
            Invocation::record(invocations, m.offset, i);
            let count = u32::try_from(i.operand(usize::from(!i.name.starts_with("wide.")))?)?;
            let start = i.operands.last().context("super range")?.value;
            ensure!(
                count <= 65535
                    && start >= 0
                    && start + i64::from(count) <= i64::from(c.num_vregs + c.num_args),
                "super register range out of bounds"
            );
            assign(Expr::call(
                Expr::Super,
                (0..count)
                    .map(|n| reg(c, start + i64::from(n)))
                    .collect::<Result<_>>()?,
            ))
        }
        "supercallspread" => {
            Invocation::record(invocations, m.offset, i);
            assign(Expr::SuperSpread(Box::new(v(1)?)))
        }
        "callruntime.supercallforwardallargs" => {
            Invocation::record(invocations, m.offset, i);
            diagnostics.insert("Default constructor argument forwarding uses the standard Symbol.iterator key; Symbol must not be replaced by application code. Application Array/arguments iterator hooks are not used.".into());
            assign(Expr::SuperForwardAllArgs)
        }
        "copyrestargs" => assign(Expr::name(format!("arg{}", i.operand(0)?))),
        "getunmappedargs" => assign(Expr::name("arguments")),
        "typeof" => assign(Expr::unary("typeof", acc())),
        "neg" => assign(Expr::unary("-", acc())),
        // Two native negations perform ToNumeric once, then restore its value,
        // including BigInt and -0, without calling an application Number global.
        "tonumeric" => assign(Expr::unary("-", Expr::unary("-", acc()))),
        // ToNumber throws for BigInt, in contrast with ToNumeric.
        "tonumber" => assign(Expr::unary("+", acc())),
        "delobjprop" => assign(Expr::DeleteProperty {
            object: Box::new(v(0)?),
            key: Box::new(acc()),
        }),
        "not" => assign(Expr::unary("~", acc())),
        "istrue" | "callruntime.istrue" => assign(Expr::unary("!", Expr::unary("!", acc()))),
        "isfalse" | "callruntime.isfalse" => assign(Expr::unary("!", acc())),
        "inc" | "dec" => vec![Statement::at(
            i.offset,
            Stmt::Expr(Expr::Update {
                op: if name == "inc" { "++" } else { "--" }.into(),
                value: Box::new(acc()),
            }),
        )],
        "createemptyobject" => assign(Expr::Object(vec![])),
        "createemptyarray" => assign(Expr::Array(vec![])),
        "ldobjbyname" => assign(Expr::property(acc(), Expr::String(string()?))),
        "ldthisbyname" => assign(Expr::property(Expr::This, Expr::String(string()?))),
        "stobjbyname" => store(Expr::property(v(2)?, Expr::String(string()?)), acc()),
        "stthisbyname" => store(Expr::property(Expr::This, Expr::String(string()?)), acc()),
        "ldobjbyvalue" => assign(Expr::property(v(1)?, acc())),
        "stobjbyvalue" => store(Expr::property(v(1)?, v(2)?), acc()),
        "ldthisbyvalue" => assign(Expr::property(Expr::This, acc())),
        "stthisbyvalue" => store(Expr::property(Expr::This, v(1)?), acc()),
        "ldobjbyindex" => assign(Expr::property(
            acc(),
            Expr::Number(i.operands.last().context("index")?.value as f64),
        )),
        "stobjbyindex" => {
            let index = i
                .operands
                .iter()
                .position(|o| matches!(o.kind, OperandKind::Register))
                .context("receiver")?;
            store(
                Expr::property(
                    v(index)?,
                    Expr::Number(i.operands.last().context("index")?.value as f64),
                ),
                acc(),
            )
        }
        "tryldglobalbyname" | "ldglobalvar" => {
            let text = string()?;
            ensure!(
                valid_global(&text) && text != function_name(m),
                "global binding {text:?} cannot be represented without collision"
            );
            diagnostics.insert("External global bindings must be supplied by the original module/runtime environment.".into());
            assign(Expr::name(text))
        }
        "callarg0" | "callarg1" | "callargs2" | "callargs3" => {
            Invocation::record(invocations, m.offset, i);
            let args = i
                .operands
                .iter()
                .filter(|o| matches!(o.kind, OperandKind::Register))
                .map(|o| reg(c, o.value))
                .collect::<Result<_>>()?;
            assign(Expr::call(acc(), args))
        }
        "callrange" | "callthisrange" | "newobjrange" => {
            Invocation::record(invocations, m.offset, i);
            let count_pos = if i.name.starts_with("wide.") { 0 } else { 1 };
            let count = u32::try_from(i.operand(count_pos)?)?;
            let start = i.operands.last().context("range register")?.value;
            ensure!(count <= 65535, "call range too large");
            if name == "newobjrange" {
                ensure!(count >= 1, "newobjrange missing constructor");
                assign(Expr::New {
                    callee: Box::new(reg(c, start)?),
                    args: (1..count)
                        .map(|n| reg(c, start + i64::from(n)))
                        .collect::<Result<_>>()?,
                })
            } else if name == "callthisrange" {
                diagnostics.insert("Explicit receiver calls use the standard Reflect.apply intrinsic; it must not be replaced by application code.".into());
                assign(Expr::call_with_receiver(
                    acc(),
                    reg(c, start)?,
                    (1..=count)
                        .map(|n| reg(c, start + i64::from(n)))
                        .collect::<Result<_>>()?,
                ))
            } else {
                assign(Expr::call(
                    acc(),
                    (0..count)
                        .map(|n| reg(c, start + i64::from(n)))
                        .collect::<Result<_>>()?,
                ))
            }
        }
        "callthis0" | "callthis1" | "callthis2" | "callthis3" => {
            Invocation::record(invocations, m.offset, i);
            let args = i
                .operands
                .iter()
                .filter(|o| matches!(o.kind, OperandKind::Register))
                .map(|o| reg(c, o.value))
                .collect::<Result<Vec<_>>>()?;
            diagnostics.insert("Explicit receiver calls use the standard Reflect.apply intrinsic; it must not be replaced by application code.".into());
            assign(Expr::call_with_receiver(
                acc(),
                args[0].clone(),
                args[1..].to_vec(),
            ))
        }
        _ => bail!("opcode has no verified source lowering"),
    })
}

fn valid_global(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with("__abc_")
        && !name.starts_with("arg")
        && name != "arguments"
        && name.chars().enumerate().all(|(i, c)| {
            c == '_' || c == '$' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit())
        })
}

fn branch_condition(i: &Instruction) -> Result<Expr> {
    let acc = || Expr::name(ACC);
    // Ark interpreter-inl.cpp JEQZ/JNEZ: only booleans and numbers, not JS abstract equality.
    Ok(match i.name.as_str() {
        "jeqz" => Expr::binary(
            "||",
            Expr::binary("===", acc(), Expr::Bool(false)),
            Expr::binary("===", acc(), Expr::Number(0.0)),
        ),
        "jnez" => Expr::binary(
            "||",
            Expr::binary("===", acc(), Expr::Bool(true)),
            Expr::binary(
                "&&",
                Expr::binary(
                    "===",
                    Expr::unary("typeof", acc()),
                    Expr::String("number".into()),
                ),
                Expr::binary("!==", acc(), Expr::Number(0.0)),
            ),
        ),
        _ => bail!(
            "unsupported_instruction: {} at 0x{:x}: branch semantics not verified",
            i.name,
            i.offset
        ),
    })
}

// Forward-only graphs have a compact, exact postdominator-based region decomposition.
fn structure(blocks: &[LoweredBlock]) -> Option<Vec<Statement>> {
    let n = blocks.len();
    if n > 512 {
        return None;
    }
    let successors = |b: &LoweredBlock| match b.end {
        End::Goto(x) => vec![x],
        End::Branch(_, a, b) => vec![a, b],
        _ => vec![n],
    };
    if blocks
        .iter()
        .enumerate()
        .any(|(i, b)| successors(b).iter().any(|&s| s <= i))
    {
        return None;
    }
    let mut pd = vec![BTreeSet::new(); n + 1];
    pd[n].insert(n);
    for i in (0..n).rev() {
        let succ = successors(&blocks[i]);
        let mut set = pd[succ[0]].clone();
        for &s in &succ[1..] {
            set = set.intersection(&pd[s]).copied().collect();
        }
        set.insert(i);
        pd[i] = set;
    }
    fn linear_suffix(blocks: &[LoweredBlock], mut at: usize, stop: usize) -> bool {
        // Forward-only edges were proved above. Exception splitting can turn
        // one shared return arm into several Goto blocks; no branching suffix
        // may be duplicated and the caller still limits every block to 2 copies.
        while at != stop && at < blocks.len() {
            match blocks[at].end {
                End::Goto(next) => at = next,
                End::Return(_) | End::Throw(_) | End::Done => return stop == blocks.len(),
                End::Branch(..) => return false,
            }
        }
        at == stop
    }
    fn path(
        blocks: &[LoweredBlock],
        pd: &[BTreeSet<usize>],
        mut at: usize,
        stop: usize,
        depth: usize,
        visits: &mut [u8],
    ) -> Option<Vec<Statement>> {
        if depth > 100 {
            return None;
        }
        let mut out = Vec::new();
        while at != stop && at < blocks.len() {
            let b = &blocks[at];
            // Short-circuit tests may share a branch-free suffix, split into
            // blocks by exception tracking. Mutually exclusive emitted arms
            // may each contain it when it reaches this join or the virtual exit.
            // Forward-only edges prevent reentry; each runtime path executes it
            // once, and two copies per block bound growth by the original IR.
            if visits[at] != 0 && !(visits[at] == 1 && linear_suffix(blocks, at, stop)) {
                return None;
            }
            visits[at] += 1;
            out.extend(b.statements.clone());
            match &b.end {
                End::Done => break,
                End::Return(v) => {
                    out.push(Statement::at(b.offset, Stmt::Return(v.clone())));
                    break;
                }
                End::Throw(v) => {
                    out.push(Statement::at(b.offset, Stmt::Throw(v.clone())));
                    break;
                }
                End::Goto(next) => at = *next,
                End::Branch(cond, a, c) => {
                    let join = *pd[*a].intersection(&pd[*c]).next()?;
                    let then_body = path(blocks, pd, *a, join, depth + 1, visits)?;
                    let else_body = path(blocks, pd, *c, join, depth + 1, visits)?;
                    out.push(Statement::at(
                        b.offset,
                        Stmt::If {
                            condition: cond.clone(),
                            then_body,
                            else_body,
                        },
                    ));
                    at = join;
                }
            }
        }
        Some(out)
    }
    path(blocks, &pd, 0, n, 0, &mut vec![0; n])
}

fn state_machine_body(blocks: &[LoweredBlock], pcs: &[u32]) -> Vec<Statement> {
    let goto = |index: usize| {
        vec![
            Statement::synthetic(Stmt::Assign {
                target: Expr::name(PC),
                value: Expr::Number(f64::from(pcs[index])),
            }),
            Statement::synthetic(Stmt::Continue),
        ]
    };
    let cases = blocks
        .iter()
        .enumerate()
        .map(|(n, b)| {
            let mut body = b.statements.clone();
            match &b.end {
                End::Done => {}
                End::Return(v) => body.push(Statement::at(b.offset, Stmt::Return(v.clone()))),
                End::Throw(v) => body.push(Statement::at(b.offset, Stmt::Throw(v.clone()))),
                End::Goto(s) => body.extend(goto(*s)),
                End::Branch(c, a, d) => body.push(Statement::at(
                    b.offset,
                    Stmt::If {
                        condition: c.clone(),
                        then_body: goto(*a),
                        else_body: goto(*d),
                    },
                )),
            }
            (f64::from(pcs[n]), body)
        })
        .collect();
    vec![
        Statement::synthetic(Stmt::Let {
            name: PC.into(),
            value: Some(Expr::Number(0.0)),
        }),
        Statement::synthetic(Stmt::While {
            condition: Expr::Bool(true),
            body: vec![Statement::synthetic(Stmt::Switch {
                value: Expr::name(PC),
                cases,
            })],
        }),
    ]
}

// Inner methods are annotated before being embedded. Synthetic helper
// functions inherit the enclosing method, including property-definition PCs.
struct SetOwner(u32);
impl<'ir> VisitorMut<'ir> for SetOwner {
    fn visit_statement(&mut self, statement: &'ir mut Statement) {
        if statement.owner_method.is_none() {
            statement.owner_method = Some(self.0);
            crate::ir::visit::walk_statement_mut(self, statement);
        }
    }
}

// Scan through arrows because they inherit this method's home. Other
// methods use a distinct owner ID and cannot trigger a spurious capture.
struct UsesHome<'a>(&'a str, bool);
impl<'ir> Visitor<'ir> for UsesHome<'_> {
    fn visit_expr(&mut self, expr: &'ir Expr) {
        if matches!(expr,Expr::Name(name) if name==self.0) {
            self.1 = true;
        } else if !self.1 {
            crate::ir::visit::walk_expr(self, expr);
        }
    }
}

struct LocalNames<'a>(&'a mut BTreeSet<String>);

impl<'ir> crate::ir::visit::Visitor<'ir> for LocalNames<'_> {
    fn visit_expr(&mut self, e: &'ir Expr) {
        match e {
            Expr::Name(name) => {
                self.0.insert(name.clone());
            }
            Expr::LazyImportRead { binding } => {
                self.0.insert(binding.local.clone());
            }
            _ => crate::ir::visit::walk_expr(self, e),
        }
    }

    // Nested functions declare their own VM registers during recursive lowering.
    fn visit_function(&mut self, _: &[String], _: &[Statement]) {}
}

fn simplify(stmts: &mut Vec<Statement>) {
    for stmt in stmts.iter_mut() {
        match &mut stmt.kind {
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                simplify(then_body);
                simplify(else_body);
            }
            Stmt::Try {
                body,
                catch,
                finally,
            } => {
                simplify(body);
                if let Some(catch) = catch {
                    simplify(&mut catch.body);
                }
                simplify(finally);
            }
            Stmt::ForOf { body, .. } | Stmt::ForIn { body, .. } | Stmt::While { body, .. } => {
                simplify(body)
            }
            Stmt::Switch { cases, .. } => {
                for (_, body) in cases {
                    simplify(body);
                }
            }
            _ => {}
        }
    }
    let mut n = 0;
    while n + 1 < stmts.len() {
        let value = match &stmts[n].kind {
            Stmt::Assign {
                target: Expr::Name(t),
                value,
            } if t == ACC => Some(value.clone()),
            _ => None,
        };
        if let Some(value) = value {
            if matches!(&stmts[n+1].kind,Stmt::Return(Some(Expr::Name(t))) if t==ACC) {
                stmts[n + 1].kind = Stmt::Return(Some(value));
                let offsets = stmts.remove(n).offsets;
                stmts[n].offsets.splice(0..0, offsets);
                continue;
            }
            // Removing only constant/identifier loads overwritten immediately has no observable effect.
            // `this` is deliberately excluded: a derived receiver read can throw.
            if pure_load(&value)
                && matches!(&stmts[n+1].kind,Stmt::Assign{target:Expr::Name(t),value:v} if t==ACC && !uses_acc(v))
            {
                let offsets = stmts.remove(n).offsets;
                stmts[n].offsets.splice(0..0, offsets);
                continue;
            }
        }
        n += 1;
    }
}
fn pure_load(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Undefined
            | Expr::Null
            | Expr::Bool(_)
            | Expr::Number(_)
            | Expr::BigInt(_)
            | Expr::String(_)
    ) || matches!(e,Expr::Name(n) if n == ACC || n.starts_with("__abc_v") || n.starts_with("__abc_lex_") || n.starts_with("arg"))
}
fn uses_acc(e: &Expr) -> bool {
    let mut names = BTreeSet::new();
    LocalNames(&mut names).visit_expr(e);
    names.contains(ACC)
}

/// Lower an explicitly selected contextual body. The caller supplies shared
/// lexical/module bindings and must embed this IR in the recorded native scope.
pub(crate) fn lower_context_template(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    isa: &Isa,
    capture: &crate::lexical::Capture,
    module: &crate::module::State,
) -> Result<Lowered> {
    ensure!(
        matches!(method.function_kind(), 1 | 2 | 4 | 6 | 7),
        "NEEDS_CONTEXT: unsupported template function kind"
    );
    if method.function_kind() == 2 {
        // Kind 6 is checked at the root of lower_inner alongside its async protocol.
        check_arrow(method.code.as_ref().context("no code")?, instructions)?;
    }
    let mut context = ClosureContext {
        isa,
        arkts: method.function_kind() == 7,
        active: vec![],
        expansions: BTreeMap::new(),
        instances: 0,
        instructions: 0,
    };
    context.lower(
        abc,
        method,
        instructions,
        capture,
        Some(module),
        if matches!(method.function_kind(), 1 | 4 | 7) {
            crate::classes::Role::Ordinary
        } else {
            crate::classes::Role::Function
        },
    )
}

#[cfg(test)]
mod shared_leaf_tests {
    use super::*;

    fn block(offset: u32, end: End) -> LoweredBlock {
        LoweredBlock {
            offset,
            end,
            statements: vec![],
        }
    }
    fn leaf(offset: u32, join: usize) -> LoweredBlock {
        LoweredBlock {
            offset,
            end: End::Goto(join),
            statements: vec![Statement::at(
                offset,
                Stmt::Expr(Expr::call(Expr::name("tick"), vec![])),
            )],
        }
    }

    #[test]
    fn mutually_exclusive_shared_leaf_runs_once_including_throws() {
        // if (a || b) tick(); the leaf has two non-postdominating entries.
        let blocks = vec![
            block(0, End::Branch(Expr::name("a"), 2, 1)),
            block(1, End::Branch(Expr::name("b"), 2, 3)),
            leaf(2, 4),
            block(3, End::Goto(4)),
            block(4, End::Return(None)),
        ];
        let source = crate::emit::emit(&crate::ir::Function {
            flavor: crate::ir::FunctionFlavor::Sync,
            has_rest: false,
            name: "subject".into(),
            params: vec!["a".into(), "b".into(), "tick".into()],
            body: structure(&blocks).expect("shared leaf is bounded and closed"),
        })
        .unwrap();
        let script = format!(
            r#"
const assert=require('node:assert/strict');
{source}
for(const a of [false,true])for(const b of [false,true]){{
 let calls=0;subject(a,b,()=>calls++);assert.equal(calls,Number(a||b));
 const marker={{}};calls=0;
 if(a||b)assert.throws(()=>subject(a,b,()=>{{calls++;throw marker}}),e=>e===marker);
 else subject(a,b,()=>{{calls++;throw marker}});
 assert.equal(calls,Number(a||b));
}}
"#
        );
        let output = std::process::Command::new(
            std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()),
        )
        .args(["-e", &script])
        .output()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn shared_leaf_expansion_budget_and_backedges_remain_rejected() {
        let mut blocks = vec![
            block(0, End::Branch(Expr::name("a"), 3, 1)),
            block(1, End::Branch(Expr::name("b"), 3, 2)),
            block(2, End::Branch(Expr::name("c"), 3, 4)),
            leaf(3, 5),
            block(4, End::Goto(5)),
            block(5, End::Return(None)),
        ];
        assert!(
            structure(&blocks).is_none(),
            "a third leaf copy exceeds the bound"
        );
        blocks[3].end = End::Goto(0);
        assert!(
            structure(&blocks).is_none(),
            "backedges must remain unsupported"
        );
    }
}
