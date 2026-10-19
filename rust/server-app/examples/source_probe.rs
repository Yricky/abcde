//! Manual C1 evidence: cargo run -p abcdecoder-server --example source_probe -- <file>
use abcde::{
    abc::Abc,
    hap::HapArchive,
    isa::Isa,
    source::{ByteSource, Source},
};
use abcdecoder_server::host::file::{CACHE_CAPACITY_BYTES, CACHE_PAGE_BYTES, FileSource};
use std::{path::PathBuf, sync::atomic::Ordering, time::Instant};
fn main() -> anyhow::Result<()> {
    let path = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("usage: source_probe <file.hap|file.abc>"))?,
    );
    let file = FileSource::open(&path)?;
    let size = file.len();
    let stats = file.stats.clone();
    let source = Source::new(file);
    let start = Instant::now();
    let detail = if path.extension().is_some_and(|e| e == "hap") {
        let hap = HapArchive::open(source)?;
        let config = hap.config()?;
        let sign = hap.sign_blocks()?;
        let certificates = sign
            .as_ref()
            .map(|s| s.certificates(hap.source()))
            .transpose()?
            .map(|c| c.len());
        serde_json::json!({"kind":"hap", "entries":hap.entries().len(), "config":config.is_some(), "certificates":certificates})
    } else {
        let abc = Abc::from_source(source)?;
        let open_bytes = stats.bytes.load(Ordering::Relaxed);
        let open_reads = stats.calls.load(Ordering::Relaxed);
        let open_logical_reads = stats.logical_calls.load(Ordering::Relaxed);
        let open_elapsed_ms = start.elapsed().as_millis();
        let code = abc
            .methods
            .iter()
            .find_map(|m| m.code.as_ref())
            .ok_or_else(|| anyhow::anyhow!("no code"))?;
        let instructions = code.decode(&Isa::load()?)?;
        serde_json::json!({"kind":"abc", "classes":abc.classes.len(), "methods":abc.methods.len(), "open_bytes":open_bytes, "open_reads":open_reads, "open_logical_reads":open_logical_reads, "open_elapsed_ms":open_elapsed_ms, "first_code_bytes":code.bytes.len(), "first_instructions":instructions.len()})
    };
    println!(
        "{}",
        serde_json::json!({"input_bytes":size, "read_calls":stats.calls.load(Ordering::Relaxed), "read_bytes":stats.bytes.load(Ordering::Relaxed), "logical_calls":stats.logical_calls.load(Ordering::Relaxed), "logical_bytes":stats.logical_bytes.load(Ordering::Relaxed), "cache_page_hits":stats.cache_hits.load(Ordering::Relaxed), "cache_payload_bytes":stats.cached_bytes.load(Ordering::Relaxed), "cache_capacity_bytes":CACHE_CAPACITY_BYTES, "cache_page_bytes":CACHE_PAGE_BYTES, "elapsed_ms":start.elapsed().as_millis(), "detail":detail})
    );
    Ok(())
}
