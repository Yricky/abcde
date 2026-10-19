//! Layout verified against OpenHarmony resource_table.cpp WriteIdSet/WriteResInfo
//! and runtime hap_parser_v2.cpp. Names and values have separate ranges; only the
//! directory and qualifier associations are indexed on open, never value bytes.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const METADATA_LIMIT: u64 = 128 * 1024 * 1024;
const RESULT_LIMIT: u64 = 64 * 1024 * 1024;

/// Conservative allocation accounting, including collection spare capacity and
/// tree-node overhead. These limits exclude the caller-owned source itself.
struct AllocationBudget {
    remaining: u64,
    limit: u64,
    label: &'static str,
}
impl AllocationBudget {
    fn new(limit: u64, label: &'static str) -> Self {
        Self {
            remaining: limit,
            limit,
            label,
        }
    }
    fn charge(&mut self, bytes: u64) -> Result<()> {
        self.remaining = self.remaining.checked_sub(bytes).with_context(|| {
            format!(
                "resource_limit: RestoolV2 {} allocation exceeds {} MiB",
                self.label,
                self.limit / (1024 * 1024)
            )
        })?;
        Ok(())
    }
    fn entries(&mut self, count: u64, bytes_each: u64) -> Result<()> {
        self.charge(
            count
                .checked_mul(bytes_each)
                .context("RestoolV2 allocation estimate overflow")?,
        )
    }
}
fn vector_entry<T>() -> u64 {
    2 * std::mem::size_of::<T>() as u64
}
fn tree_entry<T>() -> u64 {
    vector_entry::<T>() + 128
}

fn item_payload_allocation(record: &Record, config: &LimitKeyConfig) -> Result<u64> {
    // name_raw uses N bytes; lossy UTF-8 can expand to 3N, and String growth
    // can retain up to twice that capacity. No name bytes are read to estimate.
    let names = record
        .name
        .length
        .checked_mul(7)
        .context("RestoolV2 name allocation overflow")?;
    // Every qualifier's rendered text is at most 22 ASCII/UTF-8 bytes, plus a
    // separator. Reserve 24 and double for limit_key String growth, as well as
    // the cloned KeyParam vector. Include the empty qualifier's "base" label.
    let qualifiers = (config.key_params.len() as u64)
        .checked_mul(vector_entry::<KeyParam>() + 48)
        .context("RestoolV2 qualifier allocation overflow")?;
    names
        .checked_add(qualifiers)
        .and_then(|n| n.checked_add(8))
        .context("RestoolV2 item allocation overflow")
}

#[derive(Debug, Clone)]
struct Record {
    res_type: ResType,
    name: ByteRange,
    info: ByteRange,
    index: ByteRange,
}
#[derive(Debug, Clone)]
pub(super) struct V2Index {
    records: BTreeMap<u32, Record>,
    mappings: Vec<Vec<IdOffset>>,
    config_groups: BTreeMap<u32, usize>,
    pool_start: u64,
}
fn bounded(source: &Source, at: u64, size: u64, end: u64) -> Result<Vec<u8>> {
    check_range(end, at, size).context("RestoolV2 section boundary")?;
    Ok(source.read(at, size)?)
}
fn section_end(at: u64, length: u32, minimum: u64, end: u64) -> Result<u64> {
    ensure!(u64::from(length) >= minimum, "RestoolV2 section too short");
    check_range(end, at, u64::from(length))?;
    Ok(at + u64::from(length))
}
pub(super) fn open(source: Source, header: ResIndexHeader) -> Result<ResourceIndex> {
    ensure!(
        header.version_text() == "RestoolV2 6.1.0.003",
        "unsupported RestoolV2 version: {}",
        header.version_text()
    );
    let data_start = u64::from(le32(&source.read(136, 4)?));
    ensure!(data_start >= 140, "RestoolV2 DATA offset precedes header");
    check_range(source.len(), data_start, 12)?;
    let mut at = 140;
    check_range(
        data_start,
        at,
        u64::from(header.limit_key_config_count) * 12,
    )?;
    let mut budget = AllocationBudget::new(METADATA_LIMIT, "metadata");
    budget.entries(
        u64::from(header.limit_key_config_count),
        vector_entry::<LimitKeyConfig>()
            + vector_entry::<Vec<IdOffset>>()
            + tree_entry::<(u32, usize)>(),
    )?;
    let mut groups = Vec::new();
    let mut config_groups = BTreeMap::new();
    for _ in 0..header.limit_key_config_count {
        let start = at;
        let raw = bounded(&source, at, 12, data_start)?;
        ensure!(&raw[..4] == b"KEYS", "RestoolV2 missing KEYS");
        let config_id = le32(&raw[4..]);
        ensure!(
            config_groups.insert(config_id, groups.len()).is_none(),
            "duplicate RestoolV2 qualifier ID"
        );
        let key_count = le32(&raw[8..]);
        at += 12;
        check_range(data_start, at, u64::from(key_count) * 8)?;
        budget.entries(u64::from(key_count), vector_entry::<KeyParam>())?;
        let mut key_params = Vec::new();
        for _ in 0..key_count {
            key_params.push(KeyParam::from_raw(u64::from_le_bytes(
                source.read(at, 8)?.try_into().unwrap(),
            )));
            at += 8;
        }
        groups.push(LimitKeyConfig {
            range: ByteRange {
                offset: start,
                length: at - start,
            },
            id_set_range: ByteRange {
                offset: 0,
                length: 0,
            },
            id_set_offset: 0,
            id_count: 0,
            key_params,
            config_id: Some(config_id),
        });
    }
    let ids_start = at;
    let raw = bounded(&source, at, 16, data_start)?;
    ensure!(&raw[..4] == b"IDSS", "RestoolV2 missing IDSS");
    let ids_end = section_end(at, le32(&raw[4..]), 16, data_start)?;
    ensure!(ids_end == data_start, "RestoolV2 IDSS does not end at DATA");
    let type_count = le32(&raw[8..]);
    let id_count = le32(&raw[12..]);
    at += 16;
    check_range(ids_end, at, u64::from(type_count) * 12)?;
    check_range(ids_end, at, u64::from(id_count) * 12)?;
    budget.entries(u64::from(type_count), tree_entry::<u32>())?;
    // Records and the DATA identity set coexist until opening completes.
    budget.entries(
        u64::from(id_count),
        tree_entry::<(u32, Record)>() + tree_entry::<u32>(),
    )?;
    let mut records = BTreeMap::new();
    let mut types = BTreeSet::new();
    for _ in 0..type_count {
        let raw = bounded(&source, at, 12, ids_end)?;
        let res_type = ResType(le32(&raw));
        ensure!(
            types.insert(res_type.0),
            "duplicate RestoolV2 resource type"
        );
        let type_end = section_end(at, le32(&raw[4..]), 12, ids_end)?;
        let count = le32(&raw[8..]);
        at += 12;
        check_range(type_end, at, u64::from(count) * 12)?;
        ensure!(
            records.len() as u64 + u64::from(count) <= u64::from(id_count),
            "RestoolV2 type ID count exceeds IDSS count"
        );
        for _ in 0..count {
            let start = at;
            let raw = bounded(&source, at, 12, type_end)?;
            let id = le32(&raw);
            let info_offset = u64::from(le32(&raw[4..]));
            let name_length = u64::from(le32(&raw[8..]));
            at += 12;
            check_range(type_end, at, name_length)?;
            ensure!(
                records
                    .insert(
                        id,
                        Record {
                            res_type,
                            name: ByteRange {
                                offset: at,
                                length: name_length
                            },
                            info: ByteRange {
                                offset: info_offset,
                                length: 0
                            },
                            index: ByteRange {
                                offset: start,
                                length: 12 + name_length
                            },
                        }
                    )
                    .is_none(),
                "duplicate RestoolV2 resource ID"
            );
            at += name_length;
        }
        ensure!(at == type_end, "RestoolV2 type length mismatch");
    }
    ensure!(
        at == ids_end && records.len() as u64 == u64::from(id_count),
        "RestoolV2 IDSS count/length mismatch"
    );
    let raw = source.read(data_start, 12)?;
    ensure!(&raw[..4] == b"DATA", "RestoolV2 missing DATA");
    let pool_start = section_end(data_start, le32(&raw[4..]), 12, source.len())?;
    ensure!(
        le32(&raw[8..]) == id_count,
        "RestoolV2 DATA ID count mismatch"
    );
    at = data_start + 12;
    check_range(pool_start, at, u64::from(id_count) * 12)?;
    let mut mappings = vec![Vec::new(); groups.len()];
    let mut seen = BTreeSet::new();
    for _ in 0..id_count {
        let start = at;
        let raw = bounded(&source, at, 12, pool_start)?;
        let id = le32(&raw);
        let record_end = section_end(at, le32(&raw[4..]), 12, pool_start)?;
        let count = le32(&raw[8..]);
        ensure!(
            record_end - at == 12 + u64::from(count) * 8,
            "RestoolV2 variant count/length mismatch"
        );
        let record = records
            .get_mut(&id)
            .context("RestoolV2 DATA ID absent from IDSS")?;
        ensure!(
            record.info.offset == at && seen.insert(id),
            "RestoolV2 DATA record offset/identity mismatch"
        );
        record.info.length = record_end - start;
        at += 12;
        ensure!(
            count as usize <= groups.len(),
            "RestoolV2 variant count exceeds qualifier count"
        );
        // Charge both retained mappings and temporary uniqueness sets before
        // reading/allocating this record's associations.
        budget.entries(
            u64::from(count),
            vector_entry::<IdOffset>() + tree_entry::<u32>(),
        )?;
        let mut configs = BTreeSet::new();
        for _ in 0..count {
            let raw = source.read(at, 8)?;
            let config = le32(&raw);
            let group = *config_groups
                .get(&config)
                .context("RestoolV2 unknown qualifier ID")?;
            ensure!(
                configs.insert(config),
                "duplicate RestoolV2 variant qualifier"
            );
            let offset = le32(&raw[4..]);
            ensure!(
                u64::from(offset) >= pool_start,
                "RestoolV2 value points into metadata"
            );
            check_range(source.len(), u64::from(offset), 2)?;
            mappings[group].push(IdOffset {
                id,
                offset,
                range: ByteRange {
                    offset: at,
                    length: 8,
                },
            });
            at += 8;
        }
    }
    ensure!(at == pool_start, "RestoolV2 DATA length mismatch");
    for (group, mappings) in groups.iter_mut().zip(&mappings) {
        group.id_set_offset = u32::try_from(ids_start)?;
        group.id_set_range = ByteRange {
            offset: ids_start,
            length: ids_end - ids_start,
        };
        group.id_count = u32::try_from(mappings.len())?;
    }
    Ok(ResourceIndex {
        source,
        header,
        groups,
        items_start: pool_start,
        v2: Some(V2Index {
            records,
            mappings,
            config_groups,
            pool_start,
        }),
    })
}
impl V2Index {
    pub(super) fn mapping(&self, index: &ResourceIndex, group: usize, n: u32) -> Result<IdOffset> {
        let mapping = *self
            .mappings
            .get(group)
            .context("qualifier group index out of bounds")?
            .get(n as usize)
            .context("ID mapping index out of bounds")?;
        self.check_mapping(index, group, &mapping)?;
        Ok(mapping)
    }
    fn check_mapping(
        &self,
        index: &ResourceIndex,
        group: usize,
        mapping: &IdOffset,
    ) -> Result<&Record> {
        let config = index
            .groups
            .get(group)
            .context("qualifier group index out of bounds")?;
        let record = self
            .records
            .get(&mapping.id)
            .context("unknown RestoolV2 resource ID")?;
        let start = record.info.offset + 12;
        ensure!(
            mapping.range.length == 8
                && mapping.range.offset >= start
                && (mapping.range.offset - start).is_multiple_of(8),
            "RestoolV2 mapping outside resource variants"
        );
        check_range(
            record.info.offset + record.info.length,
            mapping.range.offset,
            8,
        )?;
        let raw = index.source.read(mapping.range.offset, 8)?;
        ensure!(
            Some(le32(&raw)) == config.config_id && le32(&raw[4..]) == mapping.offset,
            "RestoolV2 mapping differs from qualifier/value record"
        );
        Ok(record)
    }
    pub(super) fn item(
        &self,
        index: &ResourceIndex,
        group: usize,
        mapping: &IdOffset,
    ) -> Result<ResourceItem> {
        let record = self.check_mapping(index, group, mapping)?;
        let config = &index.groups[group];
        let mut budget = AllocationBudget::new(RESULT_LIMIT, "result");
        budget.charge(vector_entry::<ResourceItem>())?;
        budget.charge(item_payload_allocation(record, config)?)?;
        let offset = u64::from(mapping.offset);
        ensure!(
            offset >= self.pool_start,
            "RestoolV2 value points into metadata"
        );
        let size = u64::from(le16(&index.source.read(offset, 2)?));
        check_range(index.source.len(), offset + 2, size)?;
        let name_raw = index.source.read(record.name.offset, record.name.length)?;
        Ok(ResourceItem {
            source: index.source.clone(),
            nul_terminated: false,
            id: mapping.id,
            res_type: record.res_type,
            file_name: String::from_utf8_lossy(&name_raw).into_owned(),
            name_raw,
            group,
            key_params: config.key_params.clone(),
            limit_key: limit_key(&config.key_params),
            range: record.index,
            data_range: ByteRange {
                offset: offset + 2,
                length: size,
            },
            name_range: record.name,
        })
    }
    fn preflight_record(
        &self,
        index: &ResourceIndex,
        id: u32,
        record: &Record,
        budget: &mut AllocationBudget,
        plan: &mut Vec<(usize, IdOffset)>,
    ) -> Result<()> {
        let count = (record.info.length - 12) / 8;
        // A small validated plan is the only retained allocation during
        // preflight. No names, qualifier clones or value prefixes are read
        // until the entire requested result is known to fit the budget.
        budget.entries(
            count,
            vector_entry::<ResourceItem>() + vector_entry::<(usize, IdOffset)>(),
        )?;
        plan.try_reserve(usize::try_from(count)?)?;
        for at in (record.info.offset + 12..record.info.offset + record.info.length).step_by(8) {
            let raw = index.source.read(at, 8)?;
            let group = *self
                .config_groups
                .get(&le32(&raw))
                .context("unknown RestoolV2 qualifier")?;
            budget.charge(item_payload_allocation(record, &index.groups[group])?)?;
            plan.push((
                group,
                IdOffset {
                    id,
                    offset: le32(&raw[4..]),
                    range: ByteRange {
                        offset: at,
                        length: 8,
                    },
                },
            ));
        }
        Ok(())
    }
    fn materialize(
        &self,
        index: &ResourceIndex,
        plan: Vec<(usize, IdOffset)>,
    ) -> Result<Vec<ResourceItem>> {
        let mut result = Vec::with_capacity(plan.len());
        for (group, mapping) in plan {
            // Revalidate against the saved plan before each read, so a changing
            // source cannot replace a preflighted qualifier with a larger one.
            result.push(self.item(index, group, &mapping)?);
        }
        Ok(result)
    }
    pub(super) fn variants(&self, index: &ResourceIndex, id: u32) -> Result<Vec<ResourceItem>> {
        let Some(record) = self.records.get(&id) else {
            return Ok(Vec::new());
        };
        let mut budget = AllocationBudget::new(RESULT_LIMIT, "result");
        let mut plan = Vec::new();
        self.preflight_record(index, id, record, &mut budget, &mut plan)?;
        self.materialize(index, plan)
    }
    pub(super) fn find(
        &self,
        index: &ResourceIndex,
        reference: &IndexString,
    ) -> Result<Vec<ResourceItem>> {
        let Some(kind) = reference.res_type else {
            return Ok(Vec::new());
        };
        let mut budget = AllocationBudget::new(RESULT_LIMIT, "result");
        let mut plan = Vec::new();
        for (&id, record) in self
            .records
            .iter()
            .filter(|(_, record)| record.res_type == kind)
        {
            // Lossy UTF-8 never shortens an encoded name. This comparison also
            // avoids fetching arbitrary large unmatched names for small queries.
            if record.name.length > reference.file_name.len() as u64 {
                continue;
            }
            let scratch = record
                .name
                .length
                .checked_mul(7)
                .context("RestoolV2 name allocation overflow")?;
            budget.charge(scratch)?;
            let matches = {
                let raw = index.source.read(record.name.offset, record.name.length)?;
                String::from_utf8_lossy(&raw) == reference.file_name
            };
            budget.remaining += scratch;
            if matches {
                self.preflight_record(index, id, record, &mut budget, &mut plan)?;
            }
        }
        // Preserve the public items()/find() order: KEYS order first, then each
        // group's physical DATA association order, independent of config IDs.
        plan.sort_unstable_by_key(|(group, mapping)| (*group, mapping.range.offset));
        self.materialize(index, plan)
    }
}
