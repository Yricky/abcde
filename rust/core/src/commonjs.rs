//! Verify the loader ABI emitted by es2panda/parser/commonjs.cpp. The entry
//! creates a single function and invokes it with the five loader arguments.
//! Its body becomes the CommonJS source. No runtime require is treated as ESM.
use crate::{
    abc::{Abc, Method},
    classes::reference,
    ir::{
        Expr, Statement,
        visit::{VisitorMut, walk_expr_mut},
    },
    isa::{Isa, OperandKind},
    metadata::ModuleRecord,
    module::{RecoveredModule, State},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;

pub const PARAMETERS: [&str; 5] = ["exports", "require", "module", "__filename", "__dirname"];

#[derive(Debug, Clone, Serialize)]
pub struct Origin {
    pub initializer: u32,
    pub body_method: u32,
    pub definition_pc: u32,
    pub call_pc: u32,
    pub parameters: [&'static str; 5],
    pub receiver: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Hidden,
    Argument(usize),
    Reflect,
    Apply,
    Body,
    List,
}

fn check_function(abc: &Abc, method: &Method) -> Result<()> {
    abc.check_default_call_type(method)?;
    ensure!(
        method.function_kind() == 1 && method.code.as_ref().is_some_and(|c| c.num_args == 8),
        "expected ordinary function with five explicit arguments"
    );
    Ok(())
}

/// Verify the actual loader call independently of the body's source coverage.
pub fn verify(abc: &Abc, record: &str, isa: &Isa) -> Result<Origin> {
    verify_inner(abc, record, isa).context("unsupported_commonjs_wrapper")
}

fn verify_inner(abc: &Abc, record: &str, isa: &Isa) -> Result<Origin> {
    ensure!(
        abc.is_commonjs(record)?
            && abc.record_field(record, "jsonFileContent")?.is_none()
            && abc.record_field(record, "moduleRecordIdx")?.is_none()
            && abc.record_field(record, "moduleRequestPhaseIdx")?.is_none()
            && abc
                .record_field(record, "isSharedModule")?
                .unwrap_or_default()
                == 0
            && abc
                .record_field(record, "hasTopLevelAwait")?
                .unwrap_or_default()
                == 0,
        "conflicting or missing CommonJS metadata"
    );
    let entry = abc.module_entry(record)?;
    check_function(abc, entry)?;
    let code = entry.code.as_ref().context("initializer code")?;
    ensure!(
        code.tries.is_empty() && code.num_vregs <= 256 && code.bytes.len() <= 512,
        "unexpected initializer layout"
    );
    let instructions = code.decode(isa)?;
    let locals = usize::try_from(code.num_vregs)?;
    let mut registers = vec![None; locals];
    registers.extend([Some(Value::Hidden); 3]);
    registers.extend((0..PARAMETERS.len()).map(|i| Some(Value::Argument(i))));
    let mut acc = None;
    let mut loaded_reflect = false;
    let mut loaded_apply = false;
    let mut definition = None;
    let mut list = false;
    let mut written = 0;
    let mut call_pc = None;
    for (pos, i) in instructions.iter().enumerate() {
        let operand = |n| -> Result<usize> { Ok(usize::try_from(i.operand(n)?)?) };
        let read = |n| -> Result<Value> {
            registers
                .get(operand(n)?)
                .copied()
                .flatten()
                .context("uninitialized or invalid register")
        };
        let string = || abc.string(reference(abc, entry, i, OperandKind::StringId)?);
        match i.name.as_str() {
            "mov" | "sta" if call_pc.is_none() => {
                let dest = operand(0)?;
                ensure!(dest < locals, "loader argument overwritten");
                let value = if i.name == "mov" {
                    read(1)?
                } else {
                    acc.context("missing accumulator")?
                };
                registers[dest] = Some(value);
            }
            "lda" if call_pc.is_none() => acc = Some(read(0)?),
            "tryldglobalbyname" if !loaded_reflect && string()? == "Reflect" => {
                loaded_reflect = true;
                acc = Some(Value::Reflect);
            }
            "ldobjbyname"
                if !loaded_apply && acc == Some(Value::Reflect) && string()? == "apply" =>
            {
                loaded_apply = true;
                acc = Some(Value::Apply);
            }
            "definefunc"
                if loaded_apply && definition.is_none() && operand(2)? == PARAMETERS.len() =>
            {
                let id = reference(abc, entry, i, OperandKind::MethodId)?;
                let body = abc.method(id).context("missing wrapper body")?;
                ensure!(
                    body.class_name == record && id != entry.offset,
                    "invalid wrapper target"
                );
                check_function(abc, body)?;
                definition = Some((id, i.offset));
                acc = Some(Value::Body);
            }
            "createemptyarray" if definition.is_some() && !list => {
                list = true;
                acc = Some(Value::List);
            }
            "stownbyindex"
                if written < PARAMETERS.len()
                    && read(1)? == Value::List
                    && operand(2)? == written
                    && acc == Some(Value::Argument(written)) =>
            {
                written += 1;
            }
            "callthis3"
                if call_pc.is_none()
                    && written == PARAMETERS.len()
                    && acc == Some(Value::Apply)
                    && read(1)? == Value::Reflect
                    && read(2)? == Value::Body
                    && read(3)? == Value::Argument(0)
                    && read(4)? == Value::List =>
            {
                call_pc = Some(i.offset);
                acc = None;
            }
            "ldundefined" if call_pc.is_some() && pos + 2 == instructions.len() => {}
            "returnundefined" if pos + 1 == instructions.len() => {
                let (body_method, definition_pc) = definition.context("missing wrapper")?;
                return Ok(Origin {
                    initializer: entry.offset,
                    body_method,
                    definition_pc,
                    call_pc: call_pc.context("missing Reflect.apply call")?,
                    parameters: PARAMETERS,
                    receiver: PARAMETERS[0],
                });
            }
            _ => bail!("unexpected {} or operands at 0x{:x}", i.name, i.offset),
        }
    }
    bail!("missing loader return")
}

// Rename only the wrapper's parameter register reads and writes. Nested
// functions have their own argN registers and refer to captures via slots.
struct Rename<'a>(&'a [String]);
impl<'ir> VisitorMut<'ir> for Rename<'_> {
    fn visit_function(&mut self, _: &'ir mut [String], _: &'ir mut [Statement]) {}
    fn visit_expr(&mut self, e: &'ir mut Expr) {
        if let Expr::Name(name) = e
            && let Some(n) = self.0.iter().position(|p| p == name)
        {
            *name = PARAMETERS[n].into();
            return;
        }
        walk_expr_mut(self, e);
    }
}

pub(crate) fn recover(abc: &Abc, record: &str, isa: &Isa) -> Result<RecoveredModule> {
    let origin = verify(abc, record, isa)?;
    let method = abc
        .method(origin.body_method)
        .context("missing wrapper body")?;
    let instructions = method.code.as_ref().context("wrapper code")?.decode(isa)?;
    let state = State {
        entry: origin.initializer,
        slots: Default::default(),
        initialized: Default::default(),
        before_call: Default::default(),
    };
    let mut lowered = crate::lower::lower_context_template(
        abc,
        method,
        &instructions,
        isa,
        &Default::default(),
        &state,
    )?;
    ensure!(
        !lowered.function.has_rest
            && lowered.function.params.len() == PARAMETERS.len()
            && lowered.imports.is_empty(),
        "unsupported_commonjs_wrapper: rest arguments or static imports"
    );
    let index = crate::analysis::Index::method(&lowered)?;
    ensure!(
        !index
            .references
            .iter()
            .any(|r| r.binding.is_none() && PARAMETERS.contains(&r.name)),
        "unsupported_commonjs_wrapper: global shadows loader parameter"
    );
    let f = &mut lowered.function;
    Rename(&f.params).visit_body(&mut f.body);
    f.params = PARAMETERS.map(String::from).to_vec();
    lowered.diagnostics.push("CommonJS source requires the original loader with exports as this, the five loader parameters, and standard Reflect.apply. Runtime require calls are not static imports.".into());
    Ok(RecoveredModule {
        record_name: record.into(),
        entry_method: origin.initializer,
        metadata: ModuleRecord::commonjs(origin),
        lowered,
    })
}
