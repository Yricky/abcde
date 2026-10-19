use abcde::{
    resindex::*,
    source::{ByteSource, ReadError, Source},
};
use std::{cell::RefCell, rc::Rc};
fn put(b: &mut [u8], at: usize, n: u32) {
    b[at..at + 4].copy_from_slice(&n.to_le_bytes());
}
fn words(b: &mut Vec<u8>, w: &[u32]) {
    for n in w {
        b.extend(n.to_le_bytes());
    }
}
struct Fixture {
    bytes: Vec<u8>,
    ids: usize,
    data: usize,
    info: usize,
    pair: usize,
    pool: usize,
}
fn fixture() -> Fixture {
    let mut b = vec![0; 140];
    let version: &[u8] = b"RestoolV2 6.1.0.003";
    b[..version.len()].copy_from_slice(version);
    put(&mut b, 132, 2);
    b.extend(b"KEYS");
    words(&mut b, &[17, 1, 0, 0x656e]);
    b.extend(b"KEYS");
    words(&mut b, &[3, 0]);
    let ids = b.len();
    b.extend(b"IDSS");
    words(&mut b, &[0, 2, 2]);
    words(&mut b, &[9, 12 + 12 + 5, 1]);
    let first = b.len();
    words(&mut b, &[0x11, 0, 5]);
    b.extend(b"title");
    words(&mut b, &[10, 12 + 12 + 5, 1]);
    let second = b.len();
    words(&mut b, &[0x22, 0, 5]);
    b.extend(b"array");
    let data = b.len();
    put(&mut b, 136, data as u32);
    put(&mut b, ids + 4, (data - ids) as u32);
    b.extend(b"DATA");
    words(&mut b, &[0, 2]);
    let info = b.len();
    put(&mut b, first + 4, info as u32);
    words(&mut b, &[0x11, 28, 2]);
    let pair = b.len();
    words(&mut b, &[3, 0, 17, 0]);
    let other = b.len();
    put(&mut b, second + 4, other as u32);
    words(&mut b, &[0x22, 20, 1]);
    let array_pair = b.len();
    words(&mut b, &[3, 0]);
    let pool = b.len();
    put(&mut b, data + 4, (pool - data) as u32);
    for (at, value) in [
        (pair, b"hello\0inside".as_slice()),
        (pair + 8, b"".as_slice()),
        (array_pair, b"\x02\0hi\0\0\0\0".as_slice()),
    ] {
        let offset = b.len() as u32;
        put(&mut b, at + 4, offset);
        b.extend((value.len() as u16).to_le_bytes());
        b.extend(value);
    }
    let size = b.len() as u32;
    put(&mut b, 128, size);
    Fixture {
        bytes: b,
        ids,
        data,
        info,
        pair,
        pool,
    }
}
fn parse(b: Vec<u8>) -> anyhow::Result<ResourceIndex> {
    ResourceIndex::new(Source::memory(b))
}
#[test]
fn v2_qualifier_identity_values_names_and_arrays() {
    let f = fixture();
    let index = parse(f.bytes).unwrap();
    assert_eq!(index.groups()[0].config_id, Some(17));
    assert_eq!(index.groups()[1].config_id, Some(3));
    assert_eq!(index.groups()[0].id_count, 1);
    assert_eq!(index.groups()[1].id_count, 2);
    let variants = index.variants(0x11).unwrap();
    assert_eq!(variants[0].limit_key, "base");
    assert_eq!(variants[1].limit_key, "en");
    assert_eq!(variants[0].file_name, "title");
    assert_eq!(variants[0].raw_data().unwrap(), b"hello\0inside");
    assert!(variants[1].raw_data().unwrap().is_empty());
    assert_eq!(
        index.variants(0x22).unwrap()[0].data().unwrap().value,
        ResourceValue::StringArray(vec!["hi".into(), "".into()])
    );
    assert_eq!(
        index
            .find(&IndexString::new("$string:title"))
            .unwrap()
            .len(),
        2
    );
    assert_eq!(index.items().count(), 3);
    assert!(index.variants(99).unwrap().is_empty());
    let mut mapping = index.mapping(0, 0).unwrap();
    mapping.id = 0x22;
    assert!(index.item(0, &mapping).is_err());
    let mut mapping = index.mapping(0, 0).unwrap();
    mapping.offset += 1;
    assert!(index.item(0, &mapping).is_err());
    let mut mapping = index.mapping(0, 0).unwrap();
    mapping.range.offset = u64::MAX;
    assert!(index.item(0, &mapping).is_err());
}
struct Counted {
    bytes: Vec<u8>,
    reads: Rc<RefCell<Vec<(u64, usize)>>>,
}
impl ByteSource for Counted {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn read_exact_at(&self, at: u64, out: &mut [u8]) -> Result<(), ReadError> {
        self.reads.borrow_mut().push((at, out.len()));
        self.bytes.read_exact_at(at, out)
    }
}
#[test]
fn v2_open_does_not_read_value_pool_and_item_only_reads_length() {
    let f = fixture();
    let pool = f.pool as u64;
    let reads = Rc::new(RefCell::new(Vec::new()));
    let index = ResourceIndex::new(Source::new(Counted {
        bytes: f.bytes,
        reads: reads.clone(),
    }))
    .unwrap();
    assert!(reads.borrow().iter().all(|(at, n)| at + *n as u64 <= pool));
    reads.borrow_mut().clear();
    let item = index.variants(0x11).unwrap().remove(0);
    assert!(reads.borrow().iter().all(|(at, n)| *at < pool || *n == 2));
    reads.borrow_mut().clear();
    assert_eq!(item.raw_data().unwrap(), b"hello\0inside");
    assert_eq!(&*reads.borrow(), &[(item.data_range.offset, 12)]);
}
#[test]
fn v2_section_lengths_counts_pointers_and_duplicate_ids_fail_closed() {
    let f = fixture();
    for (at, value) in [
        (136, 0),
        (136, u32::MAX),
        (132, u32::MAX),
        (144, 3),
        (f.ids + 4, 16),
        (f.ids + 8, u32::MAX),
        (f.ids + 12, 3),
        (f.ids + 16 + 4, 1),
        (f.ids + 16 + 8, u32::MAX),
        (f.ids + 28 + 8, u32::MAX),
        (f.ids + 28 + 4, 0),
        (f.data + 4, 12),
        (f.data + 8, 3),
        (f.info, 0x22),
        (f.info + 4, 12),
        (f.info + 8, u32::MAX),
        (f.pair, 99),
        (f.pair + 8, 3),
        (f.pair + 4, 0),
        (f.pair + 4, u32::MAX),
    ] {
        let mut b = f.bytes.clone();
        put(&mut b, at, value);
        assert!(parse(b).is_err(), "corrupt field {at}");
    }
    for length in [0, 136, 139, f.ids + 15, f.pool - 1] {
        let mut b = f.bytes[..length].to_vec();
        if length >= 132 {
            put(&mut b, 128, length as u32);
        }
        assert!(parse(b).is_err());
    }
    let mut truncated = f.bytes[..f.bytes.len() - 1].to_vec();
    let size = truncated.len() as u32;
    put(&mut truncated, 128, size);
    let truncated = parse(truncated).unwrap();
    assert!(
        truncated
            .items()
            .any(|item| item.and_then(|i| i.data()).is_err())
    );
    let mut b = f.bytes;
    b[f.pool..f.pool + 2].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(parse(b).unwrap().variants(0x11).is_err());
}
#[test]
fn v2_unknown_types_are_preserved_and_future_version_is_explicit() {
    let mut f = fixture();
    put(&mut f.bytes, f.ids + 16, 400);
    let index = parse(f.bytes).unwrap();
    assert_eq!(
        index.variants(0x11).unwrap()[0].res_type.name(),
        "UNKNOWN400"
    );
    let mut f = fixture();
    f.bytes[10] = b'7';
    assert!(
        parse(f.bytes)
            .unwrap_err()
            .to_string()
            .contains("unsupported RestoolV2 version")
    );
}

/// One shared IDSS name and many qualifiers: input size stays small while an
/// unbudgeted variants() query would clone the name twice for every result.
fn shared_name_fixture(name_len: usize, qualifier_count: u32) -> (Vec<u8>, ByteRange, u64) {
    let mut b = vec![0; 140];
    let version: &[u8] = b"RestoolV2 6.1.0.003";
    b[..version.len()].copy_from_slice(version);
    put(&mut b, 132, qualifier_count);
    for config in 0..qualifier_count {
        b.extend(b"KEYS");
        words(&mut b, &[config, 0]);
    }
    let ids = b.len();
    b.extend(b"IDSS");
    words(&mut b, &[16 + 24 + name_len as u32, 1, 1]);
    words(&mut b, &[9, 24 + name_len as u32, 1]);
    let record = b.len();
    words(&mut b, &[0x11, 0, name_len as u32]);
    let name = ByteRange {
        offset: b.len() as u64,
        length: name_len as u64,
    };
    b.resize(b.len() + name_len, b'x');
    let data = b.len();
    put(&mut b, 136, data as u32);
    b.extend(b"DATA");
    words(&mut b, &[24 + 8 * qualifier_count, 1]);
    let info = b.len();
    put(&mut b, record + 4, info as u32);
    words(&mut b, &[0x11, 12 + 8 * qualifier_count, qualifier_count]);
    let pool = b.len() + qualifier_count as usize * 8;
    for config in 0..qualifier_count {
        words(&mut b, &[config, pool as u32]);
    }
    b.extend(0u16.to_le_bytes());
    let length = b.len() as u32;
    put(&mut b, 128, length);
    assert_eq!(data - ids, 16 + 24 + name_len);
    (b, name, pool as u64)
}
fn overlaps(at: u64, length: usize, range: ByteRange) -> bool {
    at < range.offset + range.length && range.offset < at + length as u64
}
#[test]
fn v2_variant_budget_rejects_name_amplification_before_reading_any_name() {
    let (bytes, name, pool) = shared_name_fixture(1024 * 1024, 1_000);
    let reads = Rc::new(RefCell::new(Vec::new()));
    let index = ResourceIndex::new(Source::new(Counted {
        bytes,
        reads: reads.clone(),
    }))
    .unwrap();
    reads.borrow_mut().clear();
    let error = index.variants(0x11).unwrap_err().to_string();
    assert!(
        error.contains("resource_limit") && error.contains("result") && error.contains("64 MiB"),
        "{error}"
    );
    assert!(
        reads
            .borrow()
            .iter()
            .all(|(at, n)| !overlaps(*at, *n, name) && *at < pool)
    );
    // A bounded one-at-a-time inspection of this same file remains possible.
    let mapping = index.mapping(0, 0).unwrap();
    let item = index.item(0, &mapping).unwrap();
    assert_eq!(item.name_raw.len(), name.length as usize);
    assert!(item.raw_data().unwrap().is_empty());
}
#[test]
fn v2_single_item_budget_checks_worst_case_name_before_reading_it() {
    let (bytes, name, pool) = shared_name_fixture(10 * 1024 * 1024, 1);
    let reads = Rc::new(RefCell::new(Vec::new()));
    let index = ResourceIndex::new(Source::new(Counted {
        bytes,
        reads: reads.clone(),
    }))
    .unwrap();
    let mapping = index.mapping(0, 0).unwrap();
    reads.borrow_mut().clear();
    assert!(
        index
            .item(0, &mapping)
            .unwrap_err()
            .to_string()
            .contains("resource_limit")
    );
    assert!(
        reads
            .borrow()
            .iter()
            .all(|(at, n)| !overlaps(*at, *n, name) && *at < pool)
    );
}

/// Sparse source proves a huge, otherwise in-bounds count is rejected from its
/// descriptor, without reading or allocating the declared collection.
struct HeaderOnly {
    bytes: Vec<u8>,
    length: u64,
    reads: Rc<RefCell<Vec<(u64, usize)>>>,
}
impl ByteSource for HeaderOnly {
    fn len(&self) -> u64 {
        self.length
    }
    fn read_exact_at(&self, at: u64, out: &mut [u8]) -> Result<(), ReadError> {
        self.reads.borrow_mut().push((at, out.len()));
        if at + out.len() as u64 > self.bytes.len() as u64 {
            return Err(ReadError::Changed);
        }
        self.bytes.read_exact_at(at, out)
    }
}
#[test]
fn v2_metadata_budget_rejects_huge_header_and_key_counts_before_iteration() {
    for (groups, keys, expected_reads) in [(1_000_000, None, 2), (1, Some(8_000_000), 3)] {
        let length = 256 * 1024 * 1024;
        let mut bytes = vec![0; 140];
        let version: &[u8] = b"RestoolV2 6.1.0.003";
        bytes[..version.len()].copy_from_slice(version);
        put(&mut bytes, 128, length);
        put(&mut bytes, 132, groups);
        put(&mut bytes, 136, 128 * 1024 * 1024);
        if let Some(keys) = keys {
            bytes.extend(b"KEYS");
            words(&mut bytes, &[0, keys]);
        }
        let reads = Rc::new(RefCell::new(Vec::new()));
        let error = ResourceIndex::new(Source::new(HeaderOnly {
            bytes,
            length: u64::from(length),
            reads: reads.clone(),
        }))
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("resource_limit")
                && error.contains("metadata")
                && error.contains("128 MiB"),
            "{error}"
        );
        assert_eq!(reads.borrow().len(), expected_reads);
    }
}

#[test]
fn v2_find_shares_the_aggregate_budget_and_never_reads_unmatched_values() {
    let (bytes, name, pool) = shared_name_fixture(1024 * 1024, 1_000);
    let reads = Rc::new(RefCell::new(Vec::new()));
    let index = ResourceIndex::new(Source::new(Counted {
        bytes,
        reads: reads.clone(),
    }))
    .unwrap();
    reads.borrow_mut().clear();
    let reference = IndexString::new(format!("$string:{}", "x".repeat(name.length as usize)));
    assert!(
        index
            .find(&reference)
            .unwrap_err()
            .to_string()
            .contains("resource_limit")
    );
    // Exactly one name read for matching, no per-variant name copies or values.
    assert_eq!(
        reads
            .borrow()
            .iter()
            .filter(|(at, n)| overlaps(*at, *n, name))
            .count(),
        1
    );
    assert!(reads.borrow().iter().all(|(at, _)| *at < pool));
    reads.borrow_mut().clear();
    assert!(
        index
            .find(&IndexString::new("$string:absent"))
            .unwrap()
            .is_empty()
    );
    assert!(reads.borrow().is_empty());

    let f = fixture();
    let pool = f.pool as u64;
    let reads = Rc::new(RefCell::new(Vec::new()));
    let index = ResourceIndex::new(Source::new(Counted {
        bytes: f.bytes,
        reads: reads.clone(),
    }))
    .unwrap();
    reads.borrow_mut().clear();
    assert!(
        index
            .find(&IndexString::new("$string:other"))
            .unwrap()
            .is_empty()
    );
    assert!(reads.borrow().iter().all(|(at, _)| *at < pool));
    let found = index.find(&IndexString::new("$string:title")).unwrap();
    assert_eq!(
        found.iter().map(|i| i.group).collect::<Vec<_>>(),
        vec![0, 1]
    );
}
