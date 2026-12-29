use abcde::{MethodFormat, module::ModuleFormat};
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "abcde",
    version,
    about = "Ark ABC → CFG → source IR → Oxc AST → JavaScript",
    after_help = "Method output consists of reconstructed fragments. Module output preserves the verified record loader.\n\
                --view defaults to full. --ir always records the original recovered IR before simplification.\n\
                Method --method accepts decimal or 0x-prefixed hex offsets.\n\
                Non-scan --out/--ir files and scan report directories are never overwritten."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// List method metadata (offset, name, class, registers, code size)
    Inspect(InspectArgs),
    /// Disassemble one method to decoded instruction JSON
    Disasm(DisasmArgs),
    /// Decompile one method to a JavaScript or ArkTS fragment
    Decompile(DecompileArgs),
    /// Export one method's source IR, CFG, def-use and call origins without source
    MethodIr(MethodIrArgs),
    /// Export one record's module IR and analyses without source
    ModuleIr(ModuleIrArgs),
    /// Recover a complete module by exact record name
    Module(ModuleArgs),
    /// Scan every method across all ABC entries and write a report directory
    Scan(ScanArgs),
    /// Scan module recovery by record across all ABC entries
    ScanModules(ScanModulesArgs),
    /// Build a context index across all ABC entries independently of source generation
    IndexContexts(IndexContextsArgs),
    /// Recover contextual IR with explicit external bindings for one context ID
    ContextIr(ContextIrArgs),
}

#[derive(Args, Clone, Debug)]
pub struct InspectArgs {
    /// Input .abc or .hap file
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// ABC entry name inside HAP (required when HAP has multiple ABCs)
    #[arg(long, value_name = "NAME")]
    pub entry: Option<String>,
    /// Substring filter matched against method name or class name
    #[arg(long, value_name = "TEXT")]
    pub filter: Option<String>,
    /// Maximum number of methods returned (default 20)
    #[arg(long, value_parser = parse_limit, value_name = "N")]
    pub limit: Option<usize>,
}

#[derive(Args, Clone, Debug)]
pub struct MethodSelector {
    /// Input .abc or .hap file
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// Method record offset (decimal, or hex with 0x prefix)
    #[arg(long, value_parser = parse_method_offset, value_name = "OFFSET")]
    pub method: u32,
    /// ABC entry name inside HAP (required when HAP has multiple ABCs)
    #[arg(long, value_name = "NAME")]
    pub entry: Option<String>,
}

#[derive(Args, Clone, Debug)]
pub struct DisasmArgs {
    #[command(flatten)]
    pub selector: MethodSelector,
    /// Write instructions JSON to a new file instead of stdout
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Full,
    Simplified,
}

#[derive(Args, Clone, Debug)]
pub struct DecompileArgs {
    #[command(flatten)]
    pub selector: MethodSelector,
    /// Write recovered source to a new file instead of stdout
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
    /// Also write pre-simplification IR/CFG sidecar JSON to a new file
    #[arg(long, value_name = "FILE")]
    pub ir: Option<PathBuf>,
    /// Source view: full (default) or simplified
    #[arg(long, value_parser = parse_view, default_value = "full", value_name = "VIEW")]
    pub view: View,
    /// Output dialect: esm (.js, default) or arkts (allows lazy imports, .ts)
    #[arg(long, value_parser = parse_method_format, default_value = "esm", value_name = "FORMAT")]
    pub format: MethodFormat,
}

#[derive(Args, Clone, Debug)]
pub struct MethodIrArgs {
    #[command(flatten)]
    pub selector: MethodSelector,
    /// Write IR/analysis JSON to a new file (required)
    #[arg(long, value_name = "FILE")]
    pub out: PathBuf,
}

#[derive(Args, Clone, Debug)]
pub struct ModuleIrArgs {
    /// Input .abc or .hap file
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// Exact module record name
    #[arg(long, value_name = "RECORD")]
    pub record: String,
    /// ABC entry name inside HAP
    #[arg(long, value_name = "NAME")]
    pub entry: Option<String>,
    /// Write module IR/analysis JSON to a new file (required)
    #[arg(long, value_name = "FILE")]
    pub out: PathBuf,
}

#[derive(Args, Clone, Debug)]
pub struct ModuleArgs {
    /// Input .abc or .hap file
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// Exact module record name
    #[arg(long, value_name = "RECORD")]
    pub record: String,
    /// ABC entry name inside HAP
    #[arg(long, value_name = "NAME")]
    pub entry: Option<String>,
    /// Write recovered module source to a new file instead of stdout
    #[arg(long, value_name = "FILE")]
    pub out: Option<PathBuf>,
    /// Also write pre-simplification IR/CFG sidecar JSON to a new file
    #[arg(long, value_name = "FILE")]
    pub ir: Option<PathBuf>,
    /// Module format: esm (.mjs, default), arkts (.ts), or commonjs (.cjs loader body)
    #[arg(long, value_parser = parse_module_format, default_value = "esm", value_name = "FORMAT")]
    pub format: ModuleFormat,
    /// Source view: full (default) or simplified
    #[arg(long, value_parser = parse_view, default_value = "full", value_name = "VIEW")]
    pub view: View,
}

#[derive(Args, Clone, Debug)]
pub struct ScanArgs {
    /// Input .abc or .hap file
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// New report directory to create (required)
    #[arg(long, value_name = "DIR")]
    pub out: PathBuf,
    /// Maximum methods scanned per ABC (default: all)
    #[arg(long, value_parser = parse_limit, value_name = "N")]
    pub limit: Option<usize>,
    /// Write source and IR for every recovered method (default: first 20 per ABC)
    #[arg(long)]
    pub emit_all: bool,
    /// Method fragment format: esm or arkts (default: esm)
    #[arg(long, value_parser = parse_method_format, default_value = "esm", value_name = "FORMAT")]
    pub format: MethodFormat,
}

#[derive(Args, Clone, Debug)]
pub struct ScanModulesArgs {
    /// Input .abc or .hap file
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// New report directory to create (required)
    #[arg(long, value_name = "DIR")]
    pub out: PathBuf,
    /// Maximum records scanned per ABC (default: all)
    #[arg(long, value_parser = parse_limit, value_name = "N")]
    pub limit: Option<usize>,
    /// Write source and IR for every recovered module (default: first 20 per ABC)
    #[arg(long)]
    pub emit_all: bool,
    /// Module format: esm, arkts (CommonJS records kept as .cjs), or commonjs (default: esm)
    #[arg(long, value_parser = parse_module_format, default_value = "esm", value_name = "FORMAT")]
    pub format: ModuleFormat,
}

#[derive(Args, Clone, Debug)]
pub struct IndexContextsArgs {
    /// Input .abc or .hap file
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// New index output directory to create (required)
    #[arg(long, value_name = "DIR")]
    pub out: PathBuf,
}

#[derive(Args, Clone, Debug)]
pub struct ContextIrArgs {
    /// Input .abc or .hap file
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,
    /// Explicit context ID from contexts.jsonl
    #[arg(long, value_name = "ID")]
    pub context: String,
    /// ABC entry name inside HAP
    #[arg(long, value_name = "NAME")]
    pub entry: Option<String>,
    /// Write contextual IR JSON to a new file (required)
    #[arg(long, value_name = "FILE")]
    pub out: PathBuf,
}

fn parse_method_offset(value: &str) -> Result<u32, String> {
    if let Some(hex) = value.strip_prefix("0x") {
        u32::from_str_radix(hex, 16).map_err(|e| format!("invalid --method '{value}': {e}"))
    } else {
        value
            .parse()
            .map_err(|e| format!("invalid --method '{value}': {e}"))
    }
}

fn parse_limit(value: &str) -> Result<usize, String> {
    value
        .parse()
        .map_err(|_| format!("invalid --limit '{value}'"))
}

fn parse_view(value: &str) -> Result<View, String> {
    match value {
        "full" => Ok(View::Full),
        "simplified" => Ok(View::Simplified),
        _ => Err("invalid --view: expected full or simplified".into()),
    }
}

fn parse_method_format(value: &str) -> Result<MethodFormat, String> {
    match value {
        "esm" => Ok(MethodFormat::EcmaScript),
        "arkts" => Ok(MethodFormat::ArkTs),
        _ => Err("invalid method --format: expected esm or arkts".into()),
    }
}

fn parse_module_format(value: &str) -> Result<ModuleFormat, String> {
    match value {
        "esm" => Ok(ModuleFormat::EcmaScript),
        "arkts" => Ok(ModuleFormat::ArkTs),
        "commonjs" => Ok(ModuleFormat::CommonJs),
        _ => Err("invalid --format: expected esm, arkts or commonjs".into()),
    }
}

pub fn module_format_name(format: ModuleFormat) -> &'static str {
    match format {
        ModuleFormat::EcmaScript => "esm",
        ModuleFormat::ArkTs => "arkts",
        ModuleFormat::CommonJs => "commonjs",
    }
}
