//! Host-independent session and query operations shared by WASM/JS hosts.
//! Source storage, validation and archive entry materialization are supplied
//! by `SessionSource`; task scheduling and cancellation flags are supplied by
//! `OpContext`.

mod module_calls;
mod resource_matrix;

use abcde::{
    abc::{Abc, Method},
    browse::AbcBrowser,
    hap::{HapArchive, HapError},
    isa::{Isa, OperandKind},
    resindex::{ResType, ResourceIndex, limit_key},
    source::{ByteSource, ReadError, Source},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub const OPERATIONS: &[&str] = &[
    "open",
    "sessions",
    "close",
    "hap",
    "entries",
    "abc",
    "modules",
    "module",
    "module_calls",
    "methods",
    "method",
    "search",
    "checksum",
    "resources",
    "resource_matrix",
    "resource",
    "media",
];
pub const ENTRY_BUDGET: u64 = 1024 * 1024 * 1024;
pub const MEDIA_BUDGET: u64 = 32 * 1024 * 1024;

pub type Result<T> = std::result::Result<T, WorkspaceError>;

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceError {
    pub code: String,
    pub message: String,
}
impl WorkspaceError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }
}
impl std::fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for WorkspaceError {}
impl From<anyhow::Error> for WorkspaceError {
    fn from(error: anyhow::Error) -> Self {
        let message = format!("{error:#}");
        let code = if message.contains("source_changed") {
            "source_changed"
        } else if message.contains("unsupported") {
            "unsupported"
        } else {
            "invalid_input"
        };
        Self::new(code, message)
    }
}
impl From<ReadError> for WorkspaceError {
    fn from(error: ReadError) -> Self {
        anyhow::Error::new(error).into()
    }
}
impl From<HapError> for WorkspaceError {
    fn from(error: HapError) -> Self {
        if let HapError::MissingEntry(index) = error {
            return Self::new("not_found", format!("HAP entry {index} does not exist"));
        }
        anyhow::Error::new(error).into()
    }
}

pub fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| WorkspaceError::invalid(format!("{key} must be a nonempty string")))
}
pub(crate) fn optional_text<'a>(value: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        _ => Err(WorkspaceError::invalid(format!("{key} must be a string"))),
    }
}
fn number(value: &Value, key: &str, default: u64) -> Result<u64> {
    match value.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| WorkspaceError::invalid(format!("{key} must be a nonnegative integer"))),
    }
}
pub fn entry_key(request: &Value) -> Result<Option<usize>> {
    if request.get("entry").is_none_or(Value::is_null) {
        return Ok(None);
    }
    Ok(Some(
        usize::try_from(number(request, "entry", 0)?)
            .map_err(|_| WorkspaceError::invalid("entry is too large"))?,
    ))
}
fn collection(items: impl Iterator<Item = Value>) -> Value {
    // The web workbench always consumes the complete list. The Compose UI has
    // no paging either; large trees are virtualized in the browser instead.
    let items: Vec<Value> = items.collect();
    let total = items.len();
    json!({"items":items,"total":total})
}
fn matches(text: &str, query: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        text.contains(query)
    } else {
        text.to_lowercase().contains(&query.to_lowercase())
    }
}
fn names(record: &str) -> (&str, &str) {
    record
        .rsplit_once('/')
        .map_or((record, ""), |(dir, name)| (name, dir))
}
fn brief(method: &Method) -> Value {
    json!({"id":method.offset.to_string(),"name":method.name,"class_name":method.class_name,"offset":method.offset,"kind":method.function_kind().to_string(),"no_code":method.code.is_none()})
}

/// Cooperative cancellation, progress reporting and cancellation flags for
/// operations that wrap byte sources. Implementors are safe to share on a
/// worker thread (native) or inside a single-threaded WASM worker.
pub trait OpContext: Send + Sync {
    fn check(&self) -> Result<()>;
    fn progress(&self, scanned: usize, total: usize);
    fn cancelled_flag(&self) -> Arc<AtomicBool>;
    fn stop_flag(&self) -> Arc<AtomicBool>;
}

/// Storage and archive-entry backend for one opened file session.
pub trait SessionSource {
    fn kind(&self) -> &'static str;
    fn validate(&mut self) -> Result<()>;
    fn has_hap(&self) -> bool;
    fn hap_archive(&self) -> Option<&HapArchive>;
    fn hap_open_entry(&mut self, entry: usize, max_bytes: u64) -> Result<Source>;
    fn root_source(&self) -> Result<Source>;
    fn hap_discard_entry(&mut self, entry: usize);

    fn source(&mut self, entry: Option<usize>) -> Result<Source> {
        match (self.has_hap(), entry) {
            (true, Some(entry)) => self.hap_open_entry(entry, ENTRY_BUDGET),
            (false, None) if self.kind() != "hap" => self.root_source(),
            (true, None) => Err(WorkspaceError::invalid(
                "HAP operation requires an entry index",
            )),
            _ => Err(WorkspaceError::invalid(
                "entry index requires a HAP session",
            )),
        }
    }
}

struct Catalog {
    index: ResourceIndex,
    briefs: Vec<Value>,
    matrix: Option<resource_matrix::Matrix>,
}

/// Parsed caches and query logic for one session, independent of host I/O.
pub struct Session<S: SessionSource> {
    pub id: String,
    pub source: S,
    // One current parsed ABC and one resource catalog per session; other tabs
    // reload on demand. This never retains a package-wide parse/decompile cache.
    abc: Option<(Option<usize>, Abc)>,
    resources: Option<(Option<usize>, Catalog)>,
}
impl<S: SessionSource> Session<S> {
    pub fn new(id: String, source: S) -> Self {
        Self {
            id,
            source,
            abc: None,
            resources: None,
        }
    }
    pub fn validate(&mut self) -> Result<()> {
        if let Err(error) = self.source.validate() {
            self.abc = None;
            self.resources = None;
            return Err(error);
        }
        Ok(())
    }
    pub fn discard_cancelled_entry(&mut self, entry: usize) {
        if self
            .abc
            .as_ref()
            .is_some_and(|(key, _)| *key == Some(entry))
        {
            self.abc = None;
        }
        if self
            .resources
            .as_ref()
            .is_some_and(|(key, _)| *key == Some(entry))
        {
            self.resources = None;
        }
        self.source.hap_discard_entry(entry);
    }
    fn abc(&mut self, entry: Option<usize>, ctx: &dyn OpContext) -> Result<&Abc> {
        if self.abc.as_ref().is_none_or(|(key, _)| *key != entry) {
            let abc = Abc::from_source(self.source.source(entry)?)?;
            ctx.check()?;
            self.validate()?;
            self.abc = Some((entry, abc));
        }
        Ok(&self.abc.as_ref().unwrap().1)
    }
    fn resources(&mut self, entry: Option<usize>, ctx: &dyn OpContext) -> Result<&Catalog> {
        if self.resources.as_ref().is_none_or(|(key, _)| *key != entry) {
            let index = ResourceIndex::new(self.source.source(entry)?)?;
            let total = index.groups().iter().map(|g| g.id_count as usize).sum();
            let mut records = BTreeMap::<u32, Value>::new();
            let mut n = 0;
            for group in 0..index.groups().len() {
                for mapping in index.mappings(group)? {
                    ctx.check()?;
                    let mapping = mapping?;
                    if let std::collections::btree_map::Entry::Vacant(record) =
                        records.entry(mapping.id)
                    {
                        let item = index.item(group, &mapping)?;
                        record.insert(json!({"id":item.id,"name":item.file_name,"type":item.res_type.name().to_lowercase(),"variant_count":0}));
                    }
                    let record = records.get_mut(&mapping.id).unwrap();
                    record["variant_count"] = json!(record["variant_count"].as_u64().unwrap() + 1);
                    n += 1;
                    if n % 256 == 0 {
                        ctx.progress(n, total);
                    }
                }
            }
            ctx.progress(total, total);
            ctx.check()?;
            self.validate()?;
            self.resources = Some((
                entry,
                Catalog {
                    index,
                    matrix: None,
                    briefs: records.into_values().collect(),
                },
            ));
        }
        Ok(&self.resources.as_ref().unwrap().1)
    }
    pub fn session_operation(
        &mut self,
        isa: &Isa,
        request: &Value,
        ctx: &dyn OpContext,
    ) -> Result<Value> {
        let op = text(request, "operation")?;
        let entry = entry_key(request)?;
        let query = optional_text(request, "query")?.unwrap_or("");
        match op {
            "hap" => {
                let hap = self
                    .source
                    .hap_archive()
                    .ok_or_else(|| WorkspaceError::invalid("HAP session required"))?;
                let config = hap.config()?;
                let sign = hap.sign_blocks()?;
                let profile = sign
                    .as_ref()
                    .map(|s| s.profile_content(hap.source()))
                    .transpose()?
                    .flatten();
                let certificates = sign
                    .as_ref()
                    .map(|s| s.certificates(hap.source()))
                    .transpose()?
                    .unwrap_or_default();
                let now_unix = request
                    .get("now_unix")
                    .and_then(Value::as_i64)
                    .unwrap_or_else(host_now_unix);
                let verification = abcde::hap::verify_hap(hap, now_unix);
                Ok(
                    json!({"entry_count":hap.entries().len(),"config":config,"profile":profile,"certificates":certificates,"sign_blocks":sign,"code_sign":"unimplemented","verification":verification}),
                )
            }
            "entries" => {
                let hap = self
                    .source
                    .hap_archive()
                    .ok_or_else(|| WorkspaceError::invalid("HAP session required"))?;
                Ok(collection(hap.entries().iter().filter(|e| matches(&e.name,query,false)).map(|e| json!({"index":e.index,"name":e.name,"size":e.size,"compressed_size":e.compressed_size,"compression":e.compression,"is_directory":e.is_directory}))))
            }
            "media" => {
                let entry = entry.ok_or_else(|| WorkspaceError::invalid("media requires entry"))?;
                let mime = {
                    let hap = self
                        .source
                        .hap_archive()
                        .ok_or_else(|| WorkspaceError::invalid("HAP session required"))?;
                    let info = hap
                        .entry(entry)
                        .ok_or_else(|| WorkspaceError::new("not_found", "entry not found"))?;
                    image_mime(&info.name).ok_or_else(|| {
                        WorkspaceError::new(
                            "unsupported",
                            "only PNG, JPEG, GIF, WebP and SVG images are served",
                        )
                    })?
                };
                let source = self.source.hap_open_entry(entry, MEDIA_BUDGET)?;
                let bytes = source.read(0, source.len())?;
                use base64::Engine;
                Ok(
                    json!({"mime":mime,"base64":base64::engine::general_purpose::STANDARD.encode(bytes)}),
                )
            }
            "resource_matrix" => {
                self.resources(entry, ctx)?;
                let hap = self.source.hap_archive();
                let catalog = &mut self.resources.as_mut().unwrap().1;
                if catalog.matrix.is_none() {
                    catalog.matrix = Some(resource_matrix::Matrix::new(&catalog.index, ctx)?);
                }
                catalog
                    .matrix
                    .as_mut()
                    .unwrap()
                    .all(&catalog.index, hap, request, ctx)
            }
            "resources" => {
                let catalog = self.resources(entry, ctx)?;
                let kind = optional_text(request, "type")?;
                let mut result = collection(
                    catalog
                        .briefs
                        .iter()
                        .filter(|r| {
                            (matches(r["name"].as_str().unwrap_or(""), query, false)
                                || matches(&r["id"].to_string(), query, false)
                                || matches(
                                    &format!("0x{:x}", r["id"].as_u64().unwrap_or(0)),
                                    query,
                                    false,
                                ))
                                && kind.is_none_or(|k| r["type"] == k)
                        })
                        .cloned(),
                );
                result["version"] = json!(catalog.index.header().version_text());
                result["types"] = json!(
                    catalog
                        .briefs
                        .iter()
                        .filter_map(|r| r["type"].as_str())
                        .collect::<std::collections::BTreeSet<_>>()
                );
                result["groups"] = json!(
                    catalog
                        .index
                        .groups()
                        .iter()
                        .map(|g| limit_key(&g.key_params))
                        .collect::<Vec<_>>()
                );
                Ok(result)
            }
            "resource" => {
                let id = u32::try_from(number(request, "resource", u64::MAX)?)
                    .map_err(|_| WorkspaceError::invalid("resource must be a u32 ID"))?;
                let catalog = self.resources(entry, ctx)?;
                let variants = catalog.index.variants(id)?;
                let first = variants
                    .first()
                    .ok_or_else(|| WorkspaceError::new("not_found", "resource not found"))?;
                let name = first.file_name.clone();
                let kind = first.res_type.name().to_lowercase();
                let module_name = self
                    .source
                    .hap_archive()
                    .map(HapArchive::config)
                    .transpose()?
                    .flatten()
                    .map(|c| c.module.name);
                let mut values = Vec::new();
                for item in variants {
                    ctx.check()?;
                    let data = item.data()?;
                    let media = if item.res_type == ResType::MEDIA {
                        if let (Some(hap), Some(module)) =
                            (self.source.hap_archive(), module_name.as_deref())
                        {
                            let mut association =
                                json!(item.media_association(module, |path| {
                                    hap.entries_named(path).count() == 1
                                })?);
                            let selected = association["path"]
                                .as_str()
                                .and_then(|path| hap.entries_named(path).next());
                            association["entry"] = if association["status"] == "found" {
                                selected.map_or(Value::Null, |e| json!(e.index))
                            } else {
                                Value::Null
                            };
                            association
                        } else {
                            json!({"status":"missing","path":null,"entry":null})
                        }
                    } else {
                        Value::Null
                    };
                    values.push(json!({"qualifier":item.limit_key,"value":data.as_string(),"raw":data.raw,"range":item.data_range,"media":media}));
                }
                Ok(json!({"id":id,"name":name,"type":kind,"variants":values}))
            }
            _ => Self::abc_operation(isa, self.abc(entry, ctx)?, request, ctx),
        }
    }
    fn abc_operation(isa: &Isa, abc: &Abc, request: &Value, ctx: &dyn OpContext) -> Result<Value> {
        let query = optional_text(request, "query")?.unwrap_or("");
        match text(request, "operation")? {
            "abc" => Ok(
                json!({"version":abc.version,"file_size":abc.header.file_size,"checksum":abc.header.checksum,"class_count":abc.classes.len(),"method_count":abc.methods.len(),"header":abc.header}),
            ),
            "modules" => {
                let mut counts = HashMap::<&str, usize>::new();
                for method in &abc.methods {
                    *counts.entry(&method.class_name).or_default() += 1;
                }
                Ok(collection(abc.classes.iter().filter(|c| matches(&c.name,query,false)).map(|class| {
                    let (name,directory) = names(&class.name);
                    json!({"id":class.name,"name":name,"directory":directory,"method_count":counts.get(class.name.as_str()).copied().unwrap_or(0)})
                })))
            }
            "module_calls" => module_calls::collect(abc, isa, text(request, "record")?, ctx),
            "module" => {
                let record = text(request, "record")?;
                let class = abc
                    .classes
                    .iter()
                    .find(|c| c.name == record)
                    .ok_or_else(|| WorkspaceError::new("not_found", "record not found"))?;
                let (metadata, metadata_error) = match abc.module_record(record) {
                    Ok(metadata) => (metadata, None),
                    Err(error) => (None, Some(error)),
                };
                // Shared layouts are structural facts. A failed module or an
                // unsupported peer method must not hide the other definitions.
                let mut methods = Vec::new();
                let mut sendable_classes = Vec::new();
                let mut has_concurrent = false;
                let mut sendable_diagnostics = Vec::new();
                let mut remaining = Some(100_000_usize);
                for method in abc.methods.iter().filter(|m| m.class_name == record) {
                    has_concurrent |= method.function_kind() == 7;
                    methods.push(brief(method));
                    ctx.check()?;
                    let Some(code) = &method.code else { continue };
                    if remaining.is_none() {
                        continue;
                    }
                    let instructions = match code.decode(isa) {
                        Ok(v) => v,
                        Err(e) => {
                            if sendable_diagnostics.len() < 32 {
                                sendable_diagnostics
                                    .push(format!("method 0x{:x}: {e:#}", method.offset));
                            }
                            continue;
                        }
                    };
                    for ins in instructions
                        .iter()
                        .filter(|i| i.name == abcde::sendable::DEFINE)
                    {
                        ctx.check()?;
                        match abcde::sendable::decode(abc, method, ins) {
                            Ok(class) => {
                                let Some(left) = remaining
                                    .and_then(|budget| budget.checked_sub(class.structural_cost()))
                                else {
                                    sendable_diagnostics.push(
                                        "sendable_structure_limit: shared class list truncated"
                                            .into(),
                                    );
                                    remaining = None;
                                    break;
                                };
                                remaining = Some(left);
                                sendable_classes.push(class);
                            }
                            Err(e) if sendable_diagnostics.len() < 32 => {
                                sendable_diagnostics.push(format!(
                                    "method 0x{:x}, pc 0x{:x}: {e:#}",
                                    method.offset, ins.offset
                                ))
                            }
                            Err(_) => {}
                        }
                    }
                }
                ctx.check()?;
                let recovered = if let Some(error) = metadata_error {
                    Err(error)
                } else {
                    let format = if abc.is_commonjs(record).unwrap_or(false) {
                        abcde::module::ModuleFormat::CommonJs
                    } else if has_concurrent
                        || !sendable_classes.is_empty()
                        || metadata.as_ref().is_some_and(|m| {
                            m.has_lazy_requests()
                                || m.shared
                                || abc.has_shared_request(m).unwrap_or(false)
                        })
                    {
                        abcde::module::ModuleFormat::ArkTs
                    } else {
                        abcde::module::ModuleFormat::EcmaScript
                    };
                    abcde::module::decompile_with_format(abc, record, isa, format)
                };
                ctx.check()?;
                let (
                    source,
                    source_format,
                    source_extension,
                    source_validation,
                    diagnostic,
                    simplified_source,
                    simplification_diagnostic,
                ) = match recovered {
                    Ok(value) => {
                        let (simplified_source, simplification_diagnostic) =
                            match value.simplified_source() {
                                Ok(source) => (Some(source), None),
                                Err(error) => (None, Some(format!("{error:#}"))),
                            };
                        (
                            Some(value.source),
                            Some(match value.format {
                                abcde::module::ModuleFormat::CommonJs => "commonjs",
                                abcde::module::ModuleFormat::ArkTs => "arkts",
                                abcde::module::ModuleFormat::EcmaScript => "esm",
                            }),
                            Some(value.format.extension()),
                            Some(value.format.validation()),
                            if value.lowered.diagnostics.is_empty() {
                                None
                            } else {
                                Some(value.lowered.diagnostics.join("\n"))
                            },
                            simplified_source,
                            simplification_diagnostic,
                        )
                    }
                    Err(error) => (
                        None,
                        None,
                        None,
                        None,
                        Some(format!("{error:#}")),
                        None,
                        None,
                    ),
                };
                let mut fields = Vec::new();
                for field in &class.fields {
                    fields.push(json!({"name":abc.string(field.name_offset)?,"value":field.value}));
                }
                let method_count = methods.len();
                let (name, directory) = names(record);
                let imports = metadata
                    .as_ref()
                    .map(|m| m.module_requests.clone())
                    .unwrap_or_default();
                let request_phases = metadata
                    .as_ref()
                    .and_then(|m| m.request_phases.as_ref())
                    .map(|phases| {
                        phases
                            .iter()
                            .map(|phase| {
                                if *phase == abcde::metadata::RequestPhase::Lazy {
                                    "lazy"
                                } else {
                                    "eager"
                                }
                            })
                            .collect::<Vec<_>>()
                    });
                let exports = metadata.as_ref().map(|m| json!({"local":m.local_exports,"indirect":m.indirect_exports,"star":m.star_exports}));
                let import_bindings = metadata.as_ref().map(|m| &m.imports);
                let phase_table_offset = metadata.as_ref().and_then(|m| m.phase_table_offset);
                Ok(
                    json!({"id":record,"name":name,"directory":directory,"source":source,"simplified_source":simplified_source,"simplification_diagnostic":simplification_diagnostic,"source_format":source_format,"source_extension":source_extension,"source_validation":source_validation,"diagnostic":diagnostic,"imports":imports,"import_bindings":import_bindings,"request_phases":request_phases,"phase_table_offset":phase_table_offset,"exports":exports,"sendable_classes":sendable_classes,"sendable_diagnostics":sendable_diagnostics,"fields":fields,"methods":methods,"method_count":method_count}),
                )
            }
            "methods" => {
                let record = optional_text(request, "record")?;
                if let Some(record) = record
                    && !abc.classes.iter().any(|c| c.name == record)
                {
                    return Err(WorkspaceError::new("not_found", "record not found"));
                }
                Ok(collection(
                    abc.methods
                        .iter()
                        .filter(|m| {
                            record.is_none_or(|r| m.class_name == r)
                                && matches(&m.name, query, false)
                        })
                        .map(brief),
                ))
            }
            "method" => {
                let offset = text(request, "method")?
                    .parse::<u32>()
                    .map_err(|_| WorkspaceError::invalid("method must be a decimal u32 offset"))?;
                let method = abc
                    .method(offset)
                    .ok_or_else(|| WorkspaceError::new("not_found", "method not found"))?;
                let view = text(request, "view")?;
                if !["asm", "source", "debug"].contains(&view) {
                    return Err(WorkspaceError::invalid("view must be asm, source or debug"));
                }
                let mut text = String::new();
                let mut language = "plaintext";
                let mut source_format = None;
                let mut diagnostic = None;
                let mut simplified_source = None;
                let mut simplification_diagnostic = None;
                let mut metadata = json!(method);
                if method.code.is_some() {
                    match view {
                        "asm" => {
                            let rows = AbcBrowser::from_source(abc.source().clone())?
                                .disassemble(offset, isa)?;
                            text = rows
                                .iter()
                                .map(|r| format!("{:08x}  {}", r.instruction.offset, r.text))
                                .collect::<Vec<_>>()
                                .join("\n");
                            metadata = json!({"method":method,"rows":rows});
                        }
                        "debug" => {
                            let browser = AbcBrowser::from_source(abc.source().clone())?;
                            let debug = method
                                .debug_info_offset
                                .map(|offset| browser.debug_info(offset))
                                .transpose()?;
                            let lines = debug
                                .as_ref()
                                .map(|info| browser.line_number_program(info))
                                .transpose()?;
                            metadata = json!({"method":browser.method(offset)?,"debug_info":debug,"line_number_program":lines});
                            text = serde_json::to_string_pretty(&metadata)
                                .map_err(anyhow::Error::from)?;
                            language = "json";
                        }
                        "source" => {
                            language = "javascript";
                            let recovered =
                                abcde::recover_method(abc, method, isa).and_then(|lowered| {
                                    let format = lowered.method_format();
                                    lowered.into_method(format)
                                });
                            match recovered {
                                Ok(value) => {
                                    source_format = Some(value.format);
                                    if value.format == abcde::MethodFormat::ArkTs {
                                        language = "typescript";
                                    }
                                    match value.simplified_source() {
                                        Ok(source) => simplified_source = Some(source),
                                        Err(error) => {
                                            simplification_diagnostic = Some(format!("{error:#}"))
                                        }
                                    }
                                    text = value.source;
                                    if !value.lowered.diagnostics.is_empty() {
                                        diagnostic = Some(value.lowered.diagnostics.join("\n"));
                                    }
                                }
                                Err(error) => {
                                    diagnostic = Some(format!("{error:#}"));
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                Ok(
                    json!({"method":brief(method),"text":text,"language":language,"source_format":source_format.map(abcde::MethodFormat::name),
                        "source_extension":source_format.map(abcde::MethodFormat::extension),
                        "source_validation":source_format.map(abcde::MethodFormat::validation),
                        "diagnostic":diagnostic,"metadata":metadata,"simplified_source":simplified_source,"simplification_diagnostic":simplification_diagnostic}),
                )
            }
            "search" => {
                let query = text(request, "query")?;
                let kind = text(request, "kind")?;
                if !["method", "string"].contains(&kind) {
                    return Err(WorkspaceError::invalid(
                        "search kind must be method or string",
                    ));
                }
                let sensitive = match request.get("case_sensitive") {
                    None => false,
                    Some(value) => value
                        .as_bool()
                        .ok_or_else(|| WorkspaceError::invalid("case_sensitive must be boolean"))?,
                };
                let mut items = Vec::new();
                let mut skipped_references = 0usize;
                let mut skipped_methods = 0usize;
                let mut diagnostics = Vec::new();
                for (n, method) in abc.methods.iter().enumerate() {
                    ctx.check()?;
                    let mut hit = |value: String, pc: Option<u32>| {
                        if matches(&value, query, sensitive) {
                            let mut item = json!({"method":brief(method),"text":value});
                            if let Some(pc) = pc {
                                item["pc"] = json!(pc);
                            }
                            items.push(item);
                        }
                    };
                    if kind == "method" {
                        hit(method.name.clone(), None);
                    } else if let Some(code) = &method.code {
                        let instructions = match code.decode(isa) {
                            Ok(instructions) => instructions,
                            Err(error) => {
                                search_diagnostic(error, method, None, ctx, &mut diagnostics)?;
                                skipped_methods += 1;
                                Vec::new()
                            }
                        };
                        for instruction in instructions {
                            ctx.check()?;
                            for operand in instruction
                                .operands
                                .iter()
                                .filter(|o| o.kind == OperandKind::StringId)
                            {
                                let value = (|| -> anyhow::Result<String> {
                                    let index = u32::try_from(operand.value)?;
                                    abc.string(abc.resolve_id(method, index)?)
                                })();
                                match value {
                                    Ok(value) => hit(value, Some(instruction.offset)),
                                    Err(error) => {
                                        search_diagnostic(
                                            error,
                                            method,
                                            Some(instruction.offset),
                                            ctx,
                                            &mut diagnostics,
                                        )?;
                                        skipped_references += 1;
                                    }
                                }
                            }
                        }
                    }
                    if n % 128 == 0 {
                        ctx.progress(n, abc.methods.len());
                    }
                }
                ctx.progress(abc.methods.len(), abc.methods.len());
                Ok(json!({
                    "items":items,
                    "total":items.len(),
                    "complete":skipped_references == 0 && skipped_methods == 0,
                    "skipped_references":skipped_references,
                    "skipped_methods":skipped_methods,
                    "diagnostics":diagnostics
                }))
            }
            "checksum" => {
                let source = Source::new(CancellableSource {
                    source: abc.source().clone(),
                    cancelled: ctx.cancelled_flag(),
                    stop: ctx.stop_flag(),
                });
                let checksum = AbcBrowser::from_source(source)?.checksum();
                ctx.check()?;
                let checksum = checksum?;
                Ok(
                    json!({"stored":checksum.expected,"computed":checksum.actual,"matches":checksum.matches}),
                )
            }
            _ => Err(WorkspaceError::invalid("unknown operation")),
        }
    }
}
/// Search can omit a malformed method/reference, but never a changed source or
/// cancelled job. Diagnostics are bounded independently of the number of errors.
fn search_diagnostic(
    error: anyhow::Error,
    method: &Method,
    pc: Option<u32>,
    ctx: &dyn OpContext,
    diagnostics: &mut Vec<Value>,
) -> Result<()> {
    ctx.check()?;
    let error = WorkspaceError::from(error);
    if error.code == "source_changed" || error.code == "cancelled" {
        return Err(error);
    }
    if diagnostics.len() < 20 {
        let mut diagnostic = json!({"method":brief(method),"message":error.message});
        if let Some(pc) = pc {
            diagnostic["pc"] = json!(pc);
        }
        diagnostics.push(diagnostic);
    }
    Ok(())
}
struct CancellableSource {
    source: Source,
    cancelled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}
impl ByteSource for CancellableSource {
    fn len(&self) -> u64 {
        self.source.len()
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> std::result::Result<(), ReadError> {
        if self.cancelled.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) {
            return Err(ReadError::Io("task cancelled".into()));
        }
        self.source.read_exact_at(offset, output)
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn host_now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
#[cfg(target_arch = "wasm32")]
fn host_now_unix() -> i64 {
    // Browser/Node Worker callers pass now_unix in the hap request via SessionRuntime.
    0
}

pub fn image_mime(name: &str) -> Option<&'static str> {
    match Path::new(name)
        .extension()?
        .to_str()?
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

#[cfg(test)]
mod search_error_tests {
    use super::*;
    struct TestContext {
        cancelled: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    }
    impl OpContext for TestContext {
        fn check(&self) -> Result<()> {
            if self.cancelled.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) {
                Err(WorkspaceError::new("cancelled", "task cancelled"))
            } else {
                Ok(())
            }
        }
        fn progress(&self, _scanned: usize, _total: usize) {}
        fn cancelled_flag(&self) -> Arc<AtomicBool> {
            self.cancelled.clone()
        }
        fn stop_flag(&self) -> Arc<AtomicBool> {
            self.stop.clone()
        }
    }
    #[test]
    fn source_changed_and_cancellation_abort_even_when_diagnostics_are_full() {
        let method = Method {
            offset: 100,
            name: "test".into(),
            class_name: "Search".into(),
            index_data: 0,
            debug_info_offset: None,
            annotations: Vec::new(),
            code: None,
        };
        let ctx = TestContext {
            cancelled: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let mut diagnostics = vec![Value::Null; 20];
        let error = search_diagnostic(
            anyhow::Error::new(ReadError::Changed),
            &method,
            Some(3),
            &ctx,
            &mut diagnostics,
        )
        .unwrap_err();
        assert_eq!(error.code, "source_changed");
        assert_eq!(diagnostics.len(), 20);
        ctx.cancelled.store(true, Ordering::Release);
        let error = search_diagnostic(
            anyhow::anyhow!("malformed string"),
            &method,
            Some(3),
            &ctx,
            &mut diagnostics,
        )
        .unwrap_err();
        assert_eq!(error.code, "cancelled");
        assert_eq!(diagnostics.len(), 20);
    }
}
