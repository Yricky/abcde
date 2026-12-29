//! Browser WASM bridge for `abcde-session`. Exposes a small C ABI over
//! linear memory so no WASI runtime or wasm-bindgen glue is required:
//! - `wasm_alloc(len)` / `wasm_dealloc(ptr, len)` manage input byte buffers.
//! - `wasm_open(meta_ptr, meta_len, data_ptr, data_len)` opens a named file.
//! - `wasm_call(req_ptr, req_len)` runs any JSON session/query operation.
//! - `wasm_media(req_ptr, req_len)` returns a JSON envelope for `{"session","entry"}`
//!   and stores raw image bytes in a side buffer (`wasm_media_ptr()`, `wasm_media_len()`)
//!   so large media never needs base64 encoding. Read both buffers before the next call.
//! - Both return a UTF-8 JSON envelope (`{"ok":...}`); read `wasm_result_len()`
//!   bytes from the returned pointer before calling into WASM again.

use abcde::{
    browse::AbcBrowser, hap::HapArchive, hap::HapError, isa::Isa, resindex::ResourceIndex,
    source::Source,
};
use abcde_session::{
    MEDIA_BUDGET, OPERATIONS, OpContext, Session, SessionSource, WorkspaceError, image_mime, text,
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
unsafe extern "C" {
    fn abcde_progress(scanned: u32, total: u32);
}
#[cfg(target_arch = "wasm32")]
fn report_progress(scanned: usize, total: usize) {
    unsafe {
        abcde_progress(
            scanned.min(u32::MAX as usize) as u32,
            total.min(u32::MAX as usize) as u32,
        )
    };
}
#[cfg(not(target_arch = "wasm32"))]
fn report_progress(_scanned: usize, _total: usize) {}

pub struct MemorySource {
    name: String,
    root: Source,
    kind: &'static str,
    hap: Option<HapArchive>,
    entries: HashMap<usize, Source>,
}
impl MemorySource {
    fn open(name: String, bytes: Vec<u8>) -> Result<Self, WorkspaceError> {
        let root = Source::memory(bytes);
        let head = root.read(0, root.len().min(32))?;
        let (kind, hap) = if head.starts_with(b"PANDA\0\0\0") {
            AbcBrowser::from_source(root.clone())?;
            ("abc", None)
        } else if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
            ("hap", Some(HapArchive::open(root.clone())?))
        } else if head.starts_with(b"Restool") {
            ResourceIndex::new(root.clone())?;
            ("index", None)
        } else {
            return Err(WorkspaceError::new(
                "unsupported",
                "unrecognized file magic; expected ABC, HAP/ZIP, or resources.index",
            ));
        };
        Ok(Self {
            name,
            root,
            kind,
            hap,
            entries: HashMap::new(),
        })
    }
}
impl SessionSource for MemorySource {
    fn kind(&self) -> &'static str {
        self.kind
    }
    fn validate(&mut self) -> Result<(), WorkspaceError> {
        Ok(())
    }
    fn has_hap(&self) -> bool {
        self.hap.is_some()
    }
    fn hap_archive(&self) -> Option<&HapArchive> {
        self.hap.as_ref()
    }
    fn hap_open_entry(&mut self, entry: usize, max_bytes: u64) -> abcde_session::Result<Source> {
        if let Some(source) = self.entries.get(&entry) {
            return Ok(source.clone());
        }
        // Keep integrity checks (budget, encryption, CRC, deflate size) from core,
        // then retain only memory in the browser: zero-copy views for stored
        // entries and decompressed Vec buffers for compressed entries.
        let source = {
            let hap = self
                .hap
                .as_ref()
                .ok_or_else(|| WorkspaceError::invalid("HAP session required"))?;
            let info = hap
                .entry(entry)
                .ok_or(HapError::MissingEntry(entry))
                .map_err(WorkspaceError::from)?;
            if info.compression == 0 {
                hap.extract_entry(entry, &mut std::io::sink(), max_bytes)?;
                hap.source()
                    .view(info.data_range.offset, info.size)
                    .map_err(WorkspaceError::from)?
            } else {
                Source::memory(hap.read_entry(entry, max_bytes)?)
            }
        };
        self.entries.insert(entry, source.clone());
        Ok(source)
    }
    fn root_source(&self) -> abcde_session::Result<Source> {
        Ok(self.root.clone())
    }
    fn hap_discard_entry(&mut self, entry: usize) {
        self.entries.remove(&entry);
    }
}

#[derive(Default)]
struct WasmContext {
    cancelled: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}
impl OpContext for WasmContext {
    fn check(&self) -> abcde_session::Result<()> {
        if self.cancelled.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) {
            Err(WorkspaceError::new("cancelled", "task cancelled"))
        } else {
            Ok(())
        }
    }
    fn progress(&self, scanned: usize, total: usize) {
        report_progress(scanned, total);
    }
    fn cancelled_flag(&self) -> Arc<AtomicBool> {
        self.cancelled.clone()
    }
    fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }
}

struct WasmEngine {
    sessions: HashMap<String, Session<MemorySource>>,
    isa: Isa,
    next: u64,
}
impl WasmEngine {
    fn new() -> abcde_session::Result<Self> {
        Ok(Self {
            sessions: HashMap::new(),
            isa: Isa::load()?,
            next: 0,
        })
    }
    fn dto(session: &Session<MemorySource>) -> Value {
        json!({"id":session.id,"name":session.source.name,"path":session.source.name,"kind":session.source.kind,"size":session.source.root.len()})
    }
    fn open_bytes(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
        requested_id: Option<&str>,
    ) -> abcde_session::Result<Value> {
        if let Some(id) = requested_id.filter(|id| !id.is_empty())
            && let Some(existing) = self.sessions.get_mut(id)
        {
            existing.validate()?;
            return Ok(Self::dto(existing));
        }
        let source = MemorySource::open(name.to_owned(), bytes)?;
        let id = match requested_id.filter(|id| !id.is_empty()) {
            Some(id) => {
                if let Some(num) = id.strip_prefix('s').and_then(|n| n.parse::<u64>().ok()) {
                    self.next = self.next.max(num);
                }
                id.to_owned()
            }
            None => loop {
                self.next += 1;
                let candidate = format!("s{}", self.next);
                if !self.sessions.contains_key(&candidate) {
                    break candidate;
                }
            },
        };
        let session = Session::new(id.clone(), source);
        let dto = Self::dto(&session);
        self.sessions.insert(id, session);
        Ok(dto)
    }
    fn execute(&mut self, request: Value, ctx: &dyn OpContext) -> abcde_session::Result<Value> {
        let op = text(&request, "operation")?;
        if !OPERATIONS.contains(&op) {
            return Err(WorkspaceError::invalid("unknown operation"));
        }
        if op == "open" {
            return Err(WorkspaceError::invalid("open requires binary file bytes"));
        }
        if op == "sessions" {
            let mut values = Vec::new();
            for session in self.sessions.values_mut() {
                session.validate()?;
                values.push(Self::dto(session));
            }
            values.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
            return Ok(json!(values));
        }
        let id = text(&request, "session")?;
        if op == "close" {
            self.sessions
                .remove(id)
                .ok_or_else(|| WorkspaceError::new("not_found", "session does not exist"))?;
            return Ok(Value::Null);
        }
        let isa = &self.isa;
        let session = self.sessions.get_mut(id).ok_or_else(|| {
            WorkspaceError::new("not_found", "session does not exist; reopen the file")
        })?;
        session.validate()?;
        let outcome = session.session_operation(isa, &request, ctx);
        session.validate()?;
        ctx.check()?;
        outcome
    }

    /// Raw image media bytes plus MIME without base64 encoding, sharing the
    /// same validation and budget checks as the JSON `media` operation.
    fn media_raw(
        &mut self,
        session_id: &str,
        entry: usize,
    ) -> abcde_session::Result<(String, Vec<u8>)> {
        let session = self.sessions.get_mut(session_id).ok_or_else(|| {
            WorkspaceError::new("not_found", "session does not exist; reopen the file")
        })?;
        session.validate()?;
        let result = (|| {
            let hap = session
                .source
                .hap_archive()
                .ok_or_else(|| WorkspaceError::invalid("HAP session required"))?;
            let info = hap
                .entry(entry)
                .ok_or_else(|| WorkspaceError::new("not_found", "entry not found"))?;
            let mime = image_mime(&info.name).ok_or_else(|| {
                WorkspaceError::new(
                    "unsupported",
                    "only PNG, JPEG, GIF, WebP and SVG images are served",
                )
            })?;
            let source = session.source.hap_open_entry(entry, MEDIA_BUDGET)?;
            let bytes = source.read(0, source.len())?;
            Ok((mime.to_owned(), bytes))
        })();
        session.validate()?;
        result
    }
}

thread_local! {
    static ENGINE: RefCell<Option<WasmEngine>> = const { RefCell::new(None) };
    static RESULT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static MEDIA: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn store_envelope(value: Value) -> *mut u8 {
    let bytes = serde_json::to_vec(&value).unwrap_or_else(|_| {
        br#"{"ok":false,"error":{"code":"internal","message":"result serialization failed"}}"#
            .to_vec()
    });
    RESULT.with(|slot| {
        let mut buffer = slot.borrow_mut();
        *buffer = bytes;
        buffer.as_mut_ptr()
    })
}
fn error_envelope(code: &str, message: &str) -> *mut u8 {
    store_envelope(json!({"ok":false,"error":{"code":code,"message":message}}))
}
fn run_guarded<F>(task: F) -> *mut u8
where
    F: FnOnce(&mut WasmEngine, &WasmContext) -> abcde_session::Result<Value>,
{
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ENGINE.with(|slot| {
            let mut borrow = slot.try_borrow_mut().map_err(|_| {
                WorkspaceError::new("busy", "wasm engine is already executing a request")
            })?;
            if borrow.is_none() {
                *borrow = Some(WasmEngine::new()?);
            }
            let ctx = WasmContext::default();
            let engine = borrow.as_mut().unwrap();
            task(engine, &ctx)
        })
    }))
    .unwrap_or_else(|_| Err(WorkspaceError::new("internal", "parser worker panicked")));
    match outcome {
        Ok(result) => store_envelope(json!({"ok":true,"result":result})),
        Err(error) => store_envelope(json!({"ok":false,"error":error})),
    }
}
unsafe fn read_json(ptr: *const u8, len: usize) -> abcde_session::Result<Value> {
    if ptr.is_null() || len == 0 {
        return Err(WorkspaceError::invalid("JSON argument must be non-empty"));
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    serde_json::from_slice(bytes)
        .map_err(|error| WorkspaceError::invalid(format!("invalid JSON argument: {error}")))
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::NonNull::<u8>::dangling().as_ptr();
    }
    let mut boxed = vec![0u8; len].into_boxed_slice();
    let ptr = boxed.as_mut_ptr();
    std::mem::forget(boxed);
    ptr
}

/// # Safety
/// `ptr` and `len` must come from a previous `wasm_alloc(len)` call (or be ignored when `len == 0`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    unsafe {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len)));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_result_len() -> usize {
    RESULT.with(|slot| slot.borrow().len())
}

/// # Safety
/// `req_ptr` must point to `req_len` readable bytes for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_call(req_ptr: *const u8, req_len: usize) -> *mut u8 {
    let request = match unsafe { read_json(req_ptr, req_len) } {
        Ok(request) => request,
        Err(error) => return error_envelope(&error.code, &error.message),
    };
    run_guarded(|engine, ctx| engine.execute(request, ctx))
}

/// # Safety
/// `meta_ptr`/`meta_len` and `data_ptr`/`data_len` must be valid readable buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_open(
    meta_ptr: *const u8,
    meta_len: usize,
    data_ptr: *const u8,
    data_len: usize,
) -> *mut u8 {
    let meta = match unsafe { read_json(meta_ptr, meta_len) } {
        Ok(meta) => meta,
        Err(error) => return error_envelope(&error.code, &error.message),
    };
    let name = match text(&meta, "name") {
        Ok(name) => name.to_owned(),
        Err(error) => return error_envelope(&error.code, &error.message),
    };
    let id = meta
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if data_len > 0 && data_ptr.is_null() {
        return error_envelope("invalid_request", "file buffer pointer is null");
    }
    let bytes = if data_len == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(data_ptr, data_len) }.to_vec()
    };
    run_guarded(move |engine, _ctx| engine.open_bytes(&name, bytes, id.as_deref()))
}

/// Read raw media bytes from the last successful `wasm_media` call. Valid until
/// the next call into WASM.
#[unsafe(no_mangle)]
pub extern "C" fn wasm_media_ptr() -> *const u8 {
    MEDIA.with(|slot| slot.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_media_len() -> usize {
    MEDIA.with(|slot| slot.borrow().len())
}

/// Execute `{"session":..., "entry":...}` media query without base64 encoding.
/// Returns the JSON envelope pointer (`wasm_result_len()` length); on success,
/// raw media bytes are exposed via `wasm_media_ptr()`/`wasm_media_len()`.
///
/// # Safety
/// `req_ptr` and `req_len` must point to readable UTF-8 JSON bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_media(req_ptr: *const u8, req_len: usize) -> *mut u8 {
    let request = match unsafe { read_json(req_ptr, req_len) } {
        Ok(request) => request,
        Err(error) => return error_envelope(&error.code, &error.message),
    };
    let session_id = match text(&request, "session") {
        Ok(id) => id.to_owned(),
        Err(error) => return error_envelope(&error.code, &error.message),
    };
    let entry = request.get("entry").and_then(Value::as_u64);
    let Some(entry) = entry.and_then(|v| usize::try_from(v).ok()) else {
        return error_envelope("invalid_request", "media requires integer entry index");
    };
    run_guarded(move |engine, _ctx| {
        let (mime, bytes) = engine.media_raw(&session_id, entry)?;
        MEDIA.with(|slot| *slot.borrow_mut() = bytes);
        Ok(json!({"mime": mime}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;

    const ABC_FIXTURE: &[u8] = include_bytes!("../../core/tests/fixtures/array-flow/o2.abc");
    const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\nhello-media";

    fn run(engine: &mut WasmEngine, request: Value) -> Value {
        engine
            .execute(request, &WasmContext::default())
            .unwrap_or_else(|error| panic!("operation failed: {error:#}"))
    }

    struct ZipEntrySpec {
        name: &'static str,
        data: Vec<u8>,
        deflate: bool,
    }
    fn build_zip(specs: &[ZipEntrySpec]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for spec in specs {
            let name = spec.name.as_bytes();
            let crc = crc32fast::hash(&spec.data);
            let packed = if spec.deflate {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(&spec.data).unwrap();
                enc.finish().unwrap()
            } else {
                spec.data.clone()
            };
            let method: u16 = if spec.deflate { 8 } else { 0 };
            let local_offset = out.len() as u32;
            out.extend_from_slice(&0x04034b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(spec.data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            assert_eq!(out.len() as u32 - local_offset, 30);
            out.extend_from_slice(name);
            out.extend_from_slice(&packed);

            let cd_record_offset = central.len();
            central.extend_from_slice(&0x02014b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            central.extend_from_slice(&(spec.data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&local_offset.to_le_bytes());
            assert_eq!(central.len() - cd_record_offset, 46);
            central.extend_from_slice(name);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x06054b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(specs.len() as u16).to_le_bytes());
        out.extend_from_slice(&(specs.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn module_json() -> Vec<u8> {
        br#"{"app":{"bundleName":"com.example.test","icon":"$media:icon","label":"$string:app_name","versionCode":1,"versionName":"1.0.0"},"module":{"name":"entry","type":"entry","deviceTypes":["phone"],"deliveryWithInstall":true,"installationFree":false}}"#.to_vec()
    }

    #[test]
    fn standalone_abc_supports_all_abc_queries() {
        let mut engine = WasmEngine::new().unwrap();
        let dto = engine
            .open_bytes("array-flow.abc", ABC_FIXTURE.to_vec(), None)
            .unwrap();
        assert_eq!(dto["kind"], "abc");
        assert_eq!(dto["id"], "s1");
        assert_eq!(dto["size"], ABC_FIXTURE.len());

        let modules = run(&mut engine, json!({"operation":"modules","session":"s1"}));
        assert!(modules["total"].as_u64().unwrap() > 0);
        let record = modules["items"][0]["id"].as_str().unwrap().to_owned();

        let detail = run(
            &mut engine,
            json!({"operation":"module","session":"s1","record":record}),
        );
        assert!(detail["source"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(detail["method_count"].as_u64().unwrap() > 0);
        let method_id = detail["methods"][0]["id"].as_str().unwrap().to_owned();

        for view in ["asm", "source", "debug"] {
            let m = run(
                &mut engine,
                json!({"operation":"method","session":"s1","method":method_id,"view":view}),
            );
            assert!(m["text"].is_string());
        }
        let methods = run(
            &mut engine,
            json!({"operation":"methods","session":"s1","record":record}),
        );
        assert_eq!(methods["total"], detail["method_count"]);

        let search = run(
            &mut engine,
            json!({"operation":"search","session":"s1","query":"a","kind":"method"}),
        );
        assert!(search["items"].is_array() && search["total"].is_number());
        let string_search = run(
            &mut engine,
            json!({"operation":"search","session":"s1","query":"a","kind":"string"}),
        );
        assert_eq!(string_search["complete"], true);

        let checksum = run(&mut engine, json!({"operation":"checksum","session":"s1"}));
        assert_eq!(checksum["matches"], true);

        let calls = run(
            &mut engine,
            json!({"operation":"module_calls","session":"s1","record":record}),
        );
        assert!(calls["items"].is_array());
        assert!(
            run(&mut engine, json!({"operation":"abc","session":"s1"}))["method_count"].is_number()
        );

        // Optional explicit session id keeps tab identity stable across worker restarts.
        let reopened = engine
            .open_bytes("array-flow.abc", ABC_FIXTURE.to_vec(), Some("s42"))
            .unwrap();
        assert_eq!(reopened["id"], "s42");
        let sessions = run(&mut engine, json!({"operation":"sessions"}));
        assert_eq!(sessions.as_array().unwrap().len(), 2);
        assert_eq!(
            run(&mut engine, json!({"operation":"close","session":"s42"})),
            Value::Null
        );
        assert_eq!(
            engine
                .execute(
                    json!({"operation":"abc","session":"s42"}),
                    &WasmContext::default()
                )
                .unwrap_err()
                .code,
            "not_found"
        );
    }

    #[test]
    fn hap_reads_stored_and_deflated_entries_and_media_from_memory() {
        let zip = build_zip(&[
            ZipEntrySpec {
                name: "module.json",
                data: module_json(),
                deflate: false,
            },
            ZipEntrySpec {
                name: "ets/modules.abc",
                data: ABC_FIXTURE.to_vec(),
                deflate: true,
            },
            ZipEntrySpec {
                name: "resources/base/media/icon.png",
                data: PNG_BYTES.to_vec(),
                deflate: false,
            },
        ]);
        let mut engine = WasmEngine::new().unwrap();
        let dto = engine.open_bytes("sample.hap", zip, None).unwrap();
        assert_eq!(dto["kind"], "hap");
        let session = dto["id"].as_str().unwrap();

        let hap = run(&mut engine, json!({"operation":"hap","session":session}));
        assert_eq!(hap["entry_count"], 3);
        assert_eq!(hap["config"]["module"]["name"], "entry");
        assert_eq!(hap["code_sign"], "unimplemented");

        let entries = run(
            &mut engine,
            json!({"operation":"entries","session":session}),
        );
        let items = entries["items"].as_array().unwrap();
        let abc_entry = items
            .iter()
            .find(|e| e["name"] == "ets/modules.abc")
            .unwrap()["index"]
            .as_u64()
            .unwrap();
        let png_entry = items
            .iter()
            .find(|e| e["name"] == "resources/base/media/icon.png")
            .unwrap()["index"]
            .as_u64()
            .unwrap();

        let modules = run(
            &mut engine,
            json!({"operation":"modules","session":session,"entry":abc_entry}),
        );
        assert!(modules["total"].as_u64().unwrap() > 0);
        let record = modules["items"][0]["id"].as_str().unwrap().to_owned();
        let module = run(
            &mut engine,
            json!({"operation":"module","session":session,"entry":abc_entry,"record":record}),
        );
        assert!(module["source"].as_str().is_some_and(|s| !s.is_empty()));

        let media = run(
            &mut engine,
            json!({"operation":"media","session":session,"entry":png_entry}),
        );
        assert_eq!(media["mime"], "image/png");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(media["base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(decoded, PNG_BYTES);

        let err = engine
            .execute(
                json!({"operation":"media","session":session,"entry":99}),
                &WasmContext::default(),
            )
            .unwrap_err();
        assert_eq!(err.code, "not_found");
        // Without entry index HAP ABC queries report invalid_request, like native server.
        let err = engine
            .execute(
                json!({"operation":"modules","session":session}),
                &WasmContext::default(),
            )
            .unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }

    #[test]
    fn rejects_unsupported_magic_and_unknown_operations() {
        let mut engine = WasmEngine::new().unwrap();
        let err = engine
            .open_bytes("bad.bin", b"not a package".to_vec(), None)
            .unwrap_err();
        assert_eq!(err.code, "unsupported");
        assert!(engine.sessions.is_empty());
        let err = engine
            .execute(json!({"operation":"made_up"}), &WasmContext::default())
            .unwrap_err();
        assert_eq!(err.code, "invalid_request");
    }

    unsafe fn read_envelope(ptr: *mut u8) -> Value {
        let len = wasm_result_len();
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
        serde_json::from_slice(bytes).unwrap()
    }

    #[test]
    fn c_abi_media_returns_raw_bytes_matching_json_base64() {
        unsafe {
            let zip = build_zip(&[ZipEntrySpec {
                name: "resources/base/media/icon.png",
                data: PNG_BYTES.to_vec(),
                deflate: true,
            }]);
            let meta_bytes = br#"{"name":"media.hap"}"#;
            let meta_ptr = wasm_alloc(meta_bytes.len());
            std::ptr::copy_nonoverlapping(meta_bytes.as_ptr(), meta_ptr, meta_bytes.len());
            let data_ptr = wasm_alloc(zip.len());
            std::ptr::copy_nonoverlapping(zip.as_ptr(), data_ptr, zip.len());
            let open_result = wasm_open(meta_ptr, meta_bytes.len(), data_ptr, zip.len());
            wasm_dealloc(meta_ptr, meta_bytes.len());
            wasm_dealloc(data_ptr, zip.len());
            let opened = read_envelope(open_result);
            assert_eq!(opened["ok"], true, "{opened}");
            let session = opened["result"]["id"].as_str().unwrap();

            let entries_req = format!(r#"{{"operation":"entries","session":"{session}"}}"#);
            let ep = wasm_alloc(entries_req.len());
            std::ptr::copy_nonoverlapping(entries_req.as_ptr(), ep, entries_req.len());
            let entries_ptr = wasm_call(ep, entries_req.len());
            wasm_dealloc(ep, entries_req.len());
            let entries = read_envelope(entries_ptr);
            let entry_idx = entries["result"]["items"][0]["index"]
                .as_u64()
                .unwrap()
                .to_string();

            let media_json =
                format!(r#"{{"operation":"media","session":"{session}","entry":{entry_idx}}}"#);
            let mp = wasm_alloc(media_json.len());
            std::ptr::copy_nonoverlapping(media_json.as_ptr(), mp, media_json.len());
            let json_ptr = wasm_call(mp, media_json.len());
            wasm_dealloc(mp, media_json.len());
            let json_env = read_envelope(json_ptr);
            assert_eq!(json_env["ok"], true);
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(json_env["result"]["base64"].as_str().unwrap())
                .unwrap();
            assert_eq!(decoded, PNG_BYTES);

            let raw_json = format!(r#"{{"session":"{session}","entry":{entry_idx}}}"#);
            let rp = wasm_alloc(raw_json.len());
            std::ptr::copy_nonoverlapping(raw_json.as_ptr(), rp, raw_json.len());
            let raw_ptr = wasm_media(rp, raw_json.len());
            wasm_dealloc(rp, raw_json.len());
            let raw_env = read_envelope(raw_ptr);
            assert_eq!(raw_env["ok"], true, "{raw_env}");
            assert_eq!(raw_env["result"]["mime"], "image/png");
            let raw_bytes = std::slice::from_raw_parts(wasm_media_ptr(), wasm_media_len()).to_vec();
            assert_eq!(raw_bytes, PNG_BYTES);

            let bad_json = br#"{"session":"missing","entry":0}"#;
            let bp = wasm_alloc(bad_json.len());
            std::ptr::copy_nonoverlapping(bad_json.as_ptr(), bp, bad_json.len());
            let err_ptr = wasm_media(bp, bad_json.len());
            wasm_dealloc(bp, bad_json.len());
            let err_env = read_envelope(err_ptr);
            assert_eq!(err_env["ok"], false);
            assert_eq!(err_env["error"]["code"], "not_found");
        }
    }

    #[test]
    fn c_abi_exports_roundtrip_buffers_and_free_inputs() {
        unsafe {
            let meta_bytes = br#"{"name":"array-flow.abc"}"#;
            let meta_ptr = wasm_alloc(meta_bytes.len());
            std::ptr::copy_nonoverlapping(meta_bytes.as_ptr(), meta_ptr, meta_bytes.len());
            let data_ptr = wasm_alloc(ABC_FIXTURE.len());
            std::ptr::copy_nonoverlapping(ABC_FIXTURE.as_ptr(), data_ptr, ABC_FIXTURE.len());
            let open_result = wasm_open(meta_ptr, meta_bytes.len(), data_ptr, ABC_FIXTURE.len());
            wasm_dealloc(meta_ptr, meta_bytes.len());
            wasm_dealloc(data_ptr, ABC_FIXTURE.len());
            let envelope = read_envelope(open_result);
            assert_eq!(envelope["ok"], true, "{envelope}");
            assert_eq!(envelope["result"]["id"], "s1");

            let req = br#"{"operation":"checksum","session":"s1"}"#;
            let req_ptr = wasm_alloc(req.len());
            std::ptr::copy_nonoverlapping(req.as_ptr(), req_ptr, req.len());
            let call_result = wasm_call(req_ptr, req.len());
            wasm_dealloc(req_ptr, req.len());
            let envelope = read_envelope(call_result);
            assert_eq!(envelope["ok"], true);
            assert_eq!(envelope["result"]["matches"], true);

            let bad = br#"{"operation":"abc","session":"missing"}"#;
            let bad_ptr = wasm_alloc(bad.len());
            std::ptr::copy_nonoverlapping(bad.as_ptr(), bad_ptr, bad.len());
            let fail_result = wasm_call(bad_ptr, bad.len());
            wasm_dealloc(bad_ptr, bad.len());
            let envelope = read_envelope(fail_result);
            assert_eq!(envelope["ok"], false);
            assert_eq!(envelope["error"]["code"], "not_found");
        }
    }
}
