pub mod abc;
pub mod analysis;
pub mod async_recovery;
pub mod bindings;
pub mod browse;
pub mod cfg;
pub mod classes;
pub mod context;
mod dynamic_import;
pub mod effects;
pub mod emit;
pub mod exception;
pub mod flow;
pub mod ir;
pub mod isa;
pub mod lexical;
pub mod lower;
pub mod metadata;
pub mod module;
pub mod properties;
mod readable_names;
mod reader;
pub mod sendable;
pub mod simplify;
pub mod source;

use anyhow::{Context, Result};

/// A method body reconstructed as a strict function, with ES imports when resolved.
/// Import-bearing output is a module fragment, not a restored complete module.
pub struct Decompiled {
    pub source: String,
    pub lowered: lower::Lowered,
}

impl Decompiled {
    pub fn simplified_source(&self) -> Result<String> {
        emit::emit_simplified_function(&self.lowered.function, &self.lowered.imports)
    }
}

pub fn decompile(abc: &abc::Abc, method: &abc::Method, isa: &isa::Isa) -> Result<Decompiled> {
    let code = method.code.as_ref().context("method has no code")?;
    let instructions = code.decode(isa).context("decode_failed")?;
    decompile_decoded_with_isa(abc, method, &instructions, isa)
}

pub fn decompile_decoded(
    abc: &abc::Abc,
    method: &abc::Method,
    instructions: &[isa::Instruction],
) -> Result<Decompiled> {
    let isa = isa::Isa::load()?;
    decompile_decoded_with_isa(abc, method, instructions, &isa)
}

pub fn decompile_decoded_with_isa(
    abc: &abc::Abc,
    method: &abc::Method,
    instructions: &[isa::Instruction],
    isa: &isa::Isa,
) -> Result<Decompiled> {
    let lowered = lower::lower_with_isa(abc, method, instructions, isa)?;
    let source = emit::emit_with_imports(&lowered.function, &lowered.imports)
        .context("ast_validation_failed")?;
    Ok(Decompiled { source, lowered })
}

pub mod hap;

pub mod resindex;
