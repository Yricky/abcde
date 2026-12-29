pub mod abc;
pub mod analysis;
pub mod async_recovery;
pub mod bindings;
pub mod browse;
pub(crate) mod budget;
pub mod cfg;
pub mod classes;
pub mod commonjs;
mod completion;
pub mod concurrent;
pub mod context;
mod dynamic_import;
pub mod effects;
pub mod emit;
pub mod exception;
pub mod flow;
pub mod ir;
pub mod isa;
mod iteration;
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

/// Standalone fragments cannot represent an enclosing loader wrapper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodFormat {
    EcmaScript,
    ArkTs,
}

impl MethodFormat {
    pub fn name(self) -> &'static str {
        match self {
            Self::EcmaScript => "esm",
            Self::ArkTs => "arkts",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::EcmaScript => "js",
            Self::ArkTs => "ts",
        }
    }
    pub fn validation(self) -> &'static str {
        match self {
            Self::EcmaScript => module::ModuleFormat::EcmaScript.validation(),
            Self::ArkTs => module::ModuleFormat::ArkTs.validation(),
        }
    }
}

/// A strict function projection with the resolved requests used by its body.
pub struct Decompiled {
    pub format: MethodFormat,
    pub source: String,
    pub lowered: lower::Lowered,
}

impl Decompiled {
    pub fn simplified_source(&self) -> Result<String> {
        emit::emit_function_style(
            &simplify::function(&self.lowered.function),
            &self.lowered.imports,
            true,
            self.format,
        )
    }

    pub fn output_kind(&self) -> &'static str {
        if self.format == MethodFormat::ArkTs {
            "arkts_method_fragment"
        } else if self.lowered.imports.is_empty() {
            "strict_callable_method_body"
        } else {
            "es_module_method_fragment"
        }
    }
}

impl lower::Lowered {
    pub fn method_format(&self) -> MethodFormat {
        if self
            .imports
            .iter()
            .any(|i| i.phase == metadata::RequestPhase::Lazy)
        {
            MethodFormat::ArkTs
        } else {
            MethodFormat::EcmaScript
        }
    }

    pub fn into_method(self, format: MethodFormat) -> Result<Decompiled> {
        let source = emit::emit_function_style(&self.function, &self.imports, false, format)
            .context("ast_validation_failed")?;
        Ok(Decompiled {
            format,
            source,
            lowered: self,
        })
    }

    /// Emit a standalone method fragment. A recovered module or contextual
    /// template instead requires its own surrounding bindings and dialect.
    pub fn emit_method(&self) -> Result<String> {
        emit::emit_with_imports(&self.function, &self.imports)
    }

    pub fn simplified_source(&self) -> Result<String> {
        emit::emit_simplified_function(&self.function, &self.imports)
    }
}

/// Decode and recover a single method without an Oxc program or source
/// validation. Lazy reads can be inspected even with no JS representation.
pub fn recover_method(
    abc: &abc::Abc,
    method: &abc::Method,
    isa: &isa::Isa,
) -> Result<lower::Lowered> {
    let code = method.code.as_ref().context("method has no code")?;
    let instructions = code.decode(isa).context("decode_failed")?;
    lower::lower_with_isa(abc, method, &instructions, isa)
}

pub fn decompile(abc: &abc::Abc, method: &abc::Method, isa: &isa::Isa) -> Result<Decompiled> {
    recover_method(abc, method, isa)?.into_method(MethodFormat::EcmaScript)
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
    lower::lower_with_isa(abc, method, instructions, isa)?.into_method(MethodFormat::EcmaScript)
}

pub mod hap;

pub mod resindex;
