//! Opt-in private corpus verification; prints aggregates, never resource contents.
use abcde::{resindex::ResourceIndex, source::Source};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
fn main() -> anyhow::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("usage: resindex_probe <resources.index>"))?;
    let index = ResourceIndex::new(Source::memory(std::fs::read(path)?))?;
    let mut ids = BTreeSet::new();
    let mut mappings = BTreeMap::new();
    for group in 0..index.groups().len() {
        for mapping in index.mappings(group)? {
            let mapping = mapping?;
            ids.insert(mapping.id);
            let config = index.groups()[group].config_id.unwrap_or(group as u32);
            anyhow::ensure!(
                mappings
                    .insert((mapping.id, config), (group, mapping))
                    .is_none(),
                "duplicate resource ID in qualifier group"
            );
        }
    }
    let mut hash = Sha256::new();
    let mut types = BTreeMap::<String, usize>::new();
    let mut variants = 0usize;
    let mut value_bytes = 0usize;
    // Sort lightweight mappings, then read one item at a time. Repeated
    // variants(id) would rescan every legacy IDSS table for each distinct ID.
    for ((id, config), (group, mapping)) in mappings {
        let value = index.item(group, &mapping)?;
        let data = value.data()?;
        *types.entry(value.res_type.name()).or_default() += 1;
        variants += 1;
        value_bytes += data.raw.len();
        for n in [id, value.res_type.0, config, value.key_params.len() as u32] {
            hash.update(n.to_le_bytes());
        }
        for key in &value.key_params {
            hash.update(key.raw.to_le_bytes());
        }
        hash.update((value.name_raw.len() as u32).to_le_bytes());
        hash.update(&value.name_raw);
        hash.update((data.raw.len() as u32).to_le_bytes());
        hash.update(&data.raw);
    }
    println!(
        "{}",
        serde_json::json!({"version":index.header().version_text(),"groups":index.groups().len(),"ids":ids.len(),"variants":variants,"value_bytes":value_bytes,"variants_by_type":types,"canonical_sha256":format!("{:x}",hash.finalize())})
    );
    Ok(())
}
