//! Conservative VM lowering. Unsupported semantics are errors, never comments or stub calls.
use crate::{
    abc::{Abc, Code, Method},
    cfg::{Graph, is_exit, is_jump},
    ir::{Expr, Function, Statement, Stmt},
    isa::{Instruction, Isa, OperandKind},
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeSet, HashSet};

const ACC: &str = "__abc_acc";
const PC: &str = "__abc_pc";

#[derive(Clone, Debug)]
enum End {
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
    pub parent_method: u32,
    pub definition_offset: u32,
    pub method: u32,
    pub function_kind: u8,
    pub name: String,
    pub length: u32,
    pub environments: Vec<(u32, u32)>,
}

pub struct Lowered {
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
    pub property_definitions: usize,
    pub module_origins: Vec<crate::module::SlotOrigin>,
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
        active: vec![],
        expanded: 0,
        instructions: 0,
    };
    context.lower(
        abc,
        method,
        instructions,
        &crate::lexical::Capture::default(),
        None,
    )
}

pub(crate) fn lower_module(
    abc: &Abc,
    method: &Method,
    instructions: &[Instruction],
    isa: &Isa,
    state: &crate::module::State,
) -> Result<Lowered> {
    check_arrow(method.code.as_ref().context("module code")?, instructions)
        .context("unsupported_module_implicit")?;
    let mut context = ClosureContext {
        isa,
        active: vec![],
        expanded: 0,
        instructions: 0,
    };
    context.lower(
        abc,
        method,
        instructions,
        &crate::lexical::Capture::default(),
        Some(state),
    )
}

struct ClosureContext<'a> {
    isa: &'a Isa,
    active: Vec<u32>,
    expanded: usize,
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
    ) -> Result<Lowered> {
        ensure!(
            !self.active.contains(&method.offset),
            "recursive_closure_expansion: method already on expansion path"
        );
        ensure!(
            self.active.len() < 16 && self.expanded < 128,
            "closure_expansion_limit: depth/count exceeded"
        );
        if !self.active.is_empty() {
            self.instructions += instructions.len();
            ensure!(
                self.instructions <= 100_000,
                "closure_expansion_limit: nested instruction budget exceeded"
            );
        }
        self.expanded += 1;
        self.active.push(method.offset);
        let result = lower_inner(abc, method, instructions, capture, module_state, self);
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
    ensure!(
        code.tries.is_empty(),
        "unsupported_exception_region: {} exception regions",
        code.tries.len()
    );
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
    let graph = Graph::build(instructions).context("invalid_control_flow")?;
    let dead_copies = dead_hidden_copies(code, instructions)?;
    let mut lexical =
        crate::lexical::recover_with_capture(abc, method, instructions, &graph, capture)?;
    let mut bindings = crate::bindings::recover(abc, method, instructions)?;
    let properties = crate::properties::recover(abc, method, instructions, &graph)?;
    let mut property_definitions = properties.definitions;
    let mut module_bindings = module_state
        .map(|state| crate::module::recover(method, instructions, &graph, state))
        .transpose()?
        .unwrap_or_default();
    let mut closures = Vec::new();
    let mut blocks = Vec::new();
    let mut diagnostics = BTreeSet::new();
    if property_definitions != 0 {
        diagnostics.insert("Property definitions use standard Object.defineProperty and Object.setPrototypeOf intrinsics; they must not be replaced by application code.".into());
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
        for ins in &instructions[block.instructions.clone()] {
            if dead_copies.contains(&ins.offset) {
                continue;
            }
            if ins.name == "definefunc" {
                let id = ins
                    .operands
                    .iter()
                    .find(|o| o.kind == OperandKind::MethodId)
                    .context("definefunc method ID")?;
                let child_id = abc.resolve_id(method, u32::try_from(id.value)?)?;
                let child = abc
                    .method(child_id)
                    .context("invalid_closure_method: method ID is not a local method")?;
                ensure!(
                    child.class_name == method.class_name,
                    "unsupported_cross_record_closure: different module record"
                );
                let kind = child.function_kind();
                ensure!(matches!(kind, 1 | 2), "unsupported_closure_kind: {kind}");
                let child_code = child.code.as_ref().context("closure method has no code")?;
                let decoded = context
                    .isa
                    .decode(&child_code.bytes)
                    .context("closure_decode_failed")?;
                if kind == 2 {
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
                    )
                    .with_context(|| {
                        format!("closure_body at 0x{:x} -> 0x{child_id:x}", ins.offset)
                    })?;
                let name = runtime_function_name(&child.name);
                let length =
                    u32::try_from(ins.operands.last().context("definefunc length")?.value)?;
                closures.push(ClosureOrigin {
                    parent_method: method.offset,
                    definition_offset: ins.offset,
                    method: child_id,
                    function_kind: kind,
                    name: name.clone(),
                    length,
                    environments: captured.environments(),
                });
                closures.extend(nested.closures);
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
                let function = Expr::Closure {
                    params: nested.function.params,
                    body: nested.function.body,
                    arrow: kind == 2,
                };
                let descriptor = |value| {
                    Expr::call(
                        Expr::property(Expr::name("Object"), Expr::String("setPrototypeOf".into())),
                        vec![
                            Expr::Object(vec![
                                ("value".into(), value),
                                ("configurable".into(), Expr::Bool(true)),
                            ]),
                            Expr::Null,
                        ],
                    )
                };
                let value = Expr::call(
                    Expr::property(
                        Expr::name("Object"),
                        Expr::String("defineProperties".into()),
                    ),
                    vec![
                        function,
                        Expr::Object(vec![
                            ("name".into(), descriptor(Expr::String(name))),
                            ("length".into(), descriptor(Expr::Number(length as f64))),
                        ]),
                    ],
                );
                statements.push(Statement::at(
                    ins.offset,
                    Stmt::Assign {
                        target: Expr::name(ACC),
                        value,
                    },
                ));
                continue;
            }
            if let Some(items) = lexical
                .overrides
                .get(&ins.offset)
                .or_else(|| bindings.overrides.get(&ins.offset))
                .or_else(|| properties.overrides.get(&ins.offset))
                .or_else(|| module_bindings.overrides.get(&ins.offset))
            {
                statements.extend(items.clone());
                continue;
            }
            if !is_jump(&ins.name) && !is_exit(&ins.name) {
                let mut items = lower_instruction(abc, method, code, ins, &mut diagnostics)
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
    let mut state_machine = false;
    let mut body = match structure(&blocks) {
        Some(body) => body,
        None => {
            state_machine = true;
            diagnostics.insert("Ordinary control flow is represented by a while/switch state machine; this is executable JS, not recovered source-level loop syntax.".into());
            state_machine_body(&blocks, &graph)
        }
    };
    // The entire method must first pass lowering, even for bytecode unreachable from entry.
    // Fold only adjacent accumulator assignments, preserving all non-pure operations.
    simplify(&mut body);
    let mut names = BTreeSet::new();
    collect_statements(&body, &mut names);
    let mut declarations = lexical.declarations;
    for name in names {
        if name == ACC || name.starts_with("__abc_v") {
            declarations.push(Statement::synthetic(Stmt::Let { name, value: None }));
        }
    }
    declarations.extend(body);
    Ok(Lowered {
        function: Function {
            name: function_name(method),
            params: (0..code.num_args - 3).map(|n| format!("arg{n}")).collect(),
            body: declarations,
        },
        graph,
        state_machine,
        diagnostics: diagnostics.into_iter().collect(),
        elided_offsets: dead_copies.into_iter().collect(),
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
        property_definitions,
        module_origins: module_bindings.origins,
    })
}

/// Runtime MethodLiteral strips the compiler envelope and trailing record suffix.
fn runtime_function_name(raw: &str) -> String {
    if raw.starts_with('#') {
        let name = raw.rsplit('#').next().unwrap_or("");
        name.rsplit_once('^').map_or(name, |(name, _)| name).into()
    } else {
        raw.into()
    }
}

fn check_arrow(code: &Code, instructions: &[Instruction]) -> Result<()> {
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
                        || operand.value >= i64::from(code.num_vregs + 3),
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
            let count = i.operand(usize::from(!i.name.starts_with("wide.")))?
                + i64::from(name == "callthisrange");
            let start = i.operands.last().context("range start")?.value;
            ensure!(
                start + count <= i64::from(code.num_vregs)
                    || start >= i64::from(code.num_vregs + 3),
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
            if !matches!(name, "callrange" | "callthisrange" | "newobjrange") {
                return Ok(BTreeSet::new());
            }
            let count_pos = usize::from(!i.name.starts_with("wide."));
            let count = i.operand(count_pos)? + i64::from(name == "callthisrange");
            let start = i.operands.last().context("range start")?.value;
            ensure!(
                count >= 0
                    && start >= 0
                    && start
                        .checked_add(count)
                        .is_some_and(|end| end <= i64::from(code.num_vregs + code.num_args)),
                "register range out of bounds at 0x{:x}",
                i.offset
            );
            reads.extend(start..start + count);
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

fn lower_instruction(
    abc: &Abc,
    m: &Method,
    c: &Code,
    i: &Instruction,
    diagnostics: &mut BTreeSet<String>,
) -> Result<Vec<Statement>> {
    let name = i.name.strip_prefix("wide.").unwrap_or(&i.name);
    let acc = || Expr::name(ACC);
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
        "ldundefined" => assign(Expr::Undefined),
        "ldnull" => assign(Expr::Null),
        "ldtrue" => assign(Expr::Bool(true)),
        "ldfalse" => assign(Expr::Bool(false)),
        "ldnan" => assign(Expr::binary("/", Expr::Number(0.0), Expr::Number(0.0))),
        "ldinfinity" => assign(Expr::binary("/", Expr::Number(1.0), Expr::Number(0.0))),
        "ldai" => assign(Expr::Number(i.operand(0)? as f64)),
        "fldai" => assign(Expr::Number(f64::from_bits(i.operand(0)? as u64))),
        "lda.str" => assign(Expr::String(string()?)),
        "lda" => assign(v(0)?),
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
        "getunmappedargs" => assign(Expr::name("arguments")),
        "typeof" => assign(Expr::unary("typeof", acc())),
        "neg" => assign(Expr::unary("-", acc())),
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
            let args = i
                .operands
                .iter()
                .filter(|o| matches!(o.kind, OperandKind::Register))
                .map(|o| reg(c, o.value))
                .collect::<Result<_>>()?;
            assign(Expr::call(acc(), args))
        }
        "callrange" | "callthisrange" | "newobjrange" => {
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
                assign(reflect_call(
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
            let args = i
                .operands
                .iter()
                .filter(|o| matches!(o.kind, OperandKind::Register))
                .map(|o| reg(c, o.value))
                .collect::<Result<Vec<_>>>()?;
            diagnostics.insert("Explicit receiver calls use the standard Reflect.apply intrinsic; it must not be replaced by application code.".into());
            assign(reflect_call(acc(), args[0].clone(), args[1..].to_vec()))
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

fn reflect_call(callee: Expr, receiver: Expr, args: Vec<Expr>) -> Expr {
    Expr::call(
        Expr::property(Expr::name("Reflect"), Expr::String("apply".into())),
        vec![callee, receiver, Expr::Array(args)],
    )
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
    fn path(
        blocks: &[LoweredBlock],
        pd: &[BTreeSet<usize>],
        mut at: usize,
        stop: usize,
        depth: usize,
        seen: &mut HashSet<usize>,
    ) -> Option<Vec<Statement>> {
        if depth > 100 {
            return None;
        }
        let mut out = Vec::new();
        while at != stop && at < blocks.len() {
            if !seen.insert(at) {
                return None;
            }
            let b = &blocks[at];
            out.extend(b.statements.clone());
            match &b.end {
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
                    let then_body = path(blocks, pd, *a, join, depth + 1, seen)?;
                    let else_body = path(blocks, pd, *c, join, depth + 1, seen)?;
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
    path(blocks, &pd, 0, n, 0, &mut HashSet::new())
}

fn state_machine_body(blocks: &[LoweredBlock], graph: &Graph) -> Vec<Statement> {
    let goto = |index: usize| {
        vec![
            Statement::synthetic(Stmt::Assign {
                target: Expr::name(PC),
                value: Expr::Number(f64::from(graph.blocks[index].offset)),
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
            (f64::from(graph.blocks[n].offset), body)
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

fn collect_expr(e: &Expr, names: &mut BTreeSet<String>) {
    match e {
        Expr::Name(n) => {
            names.insert(n.clone());
        }
        Expr::Unary { value, .. } | Expr::Update { value, .. } => collect_expr(value, names),
        Expr::Binary { left, right, .. } => {
            collect_expr(left, names);
            collect_expr(right, names);
        }
        Expr::Property { object, key } => {
            collect_expr(object, names);
            collect_expr(key, names);
        }
        Expr::Call { callee, args } | Expr::New { callee, args } => {
            collect_expr(callee, names);
            for a in args {
                collect_expr(a, names);
            }
        }
        Expr::Array(items) => {
            for a in items {
                collect_expr(a, names);
            }
        }
        Expr::Object(items) => {
            for (_, a) in items {
                collect_expr(a, names);
            }
        }
        _ => {}
    }
}
fn collect_statements(stmts: &[Statement], names: &mut BTreeSet<String>) {
    for s in stmts {
        match &s.kind {
            Stmt::Let { value: Some(v), .. }
            | Stmt::Return(Some(v))
            | Stmt::Expr(v)
            | Stmt::Throw(v) => collect_expr(v, names),
            Stmt::Assign { target, value } => {
                collect_expr(target, names);
                collect_expr(value, names);
            }
            Stmt::If {
                condition,
                then_body,
                else_body,
            } => {
                collect_expr(condition, names);
                collect_statements(then_body, names);
                collect_statements(else_body, names);
            }
            Stmt::While { condition, body } => {
                collect_expr(condition, names);
                collect_statements(body, names);
            }
            Stmt::Switch { value, cases } => {
                collect_expr(value, names);
                for (_, body) in cases {
                    collect_statements(body, names);
                }
            }
            _ => {}
        }
    }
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
            Stmt::While { body, .. } => simplify(body),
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
            | Expr::String(_)
            | Expr::This
    ) || matches!(e,Expr::Name(n) if n == ACC || n.starts_with("__abc_v") || n.starts_with("__abc_lex_") || n.starts_with("arg"))
}
fn uses_acc(e: &Expr) -> bool {
    let mut names = BTreeSet::new();
    collect_expr(e, &mut names);
    names.contains(ACC)
}
