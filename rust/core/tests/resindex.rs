use abcde::resindex::*;
use abcde::source::{ByteSource, ReadError, Source};
use std::{cell::RefCell, rc::Rc};

fn put32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn fixture(kind: ResType, first: &[u8]) -> Vec<u8> {
    // Two qualifier groups, one ID each, same ID with two distinct values.
    let mut bytes = vec![0; 200];
    bytes[..11].copy_from_slice(b"Restool 1.0");
    put32(&mut bytes, 132, 2);
    bytes[136..140].copy_from_slice(b"KEYS");
    put32(&mut bytes, 140, 168);
    bytes[148..152].copy_from_slice(b"KEYS");
    put32(&mut bytes, 152, 184);
    put32(&mut bytes, 156, 1);
    put32(&mut bytes, 160, KeyParam::TYPE_LANGUAGE);
    put32(&mut bytes, 164, 0x656e);
    bytes[168..172].copy_from_slice(b"IDSS");
    put32(&mut bytes, 172, 1);
    put32(&mut bytes, 176, 0x12345678);
    put32(&mut bytes, 180, 200);
    bytes[184..188].copy_from_slice(b"IDSS");
    put32(&mut bytes, 188, 1);
    put32(&mut bytes, 192, 0x12345678);
    for (index, data) in [first, &b"second"[..]].into_iter().enumerate() {
        if index == 1 {
            let offset = bytes.len() as u32;
            put32(&mut bytes, 196, offset);
        }
        let name: &[u8] = b"title";
        // OpenHarmony WriteResItem excludes the size field itself.
        let size = 12 + data.len() + 1 + name.len() + 1;
        bytes.extend((size as u32).to_le_bytes());
        bytes.extend(kind.0.to_le_bytes());
        bytes.extend(0x12345678u32.to_le_bytes());
        bytes.extend(((data.len() + 1) as u16).to_le_bytes());
        bytes.extend(data);
        bytes.push(0);
        bytes.extend(((name.len() + 1) as u16).to_le_bytes());
        bytes.extend(name);
        bytes.push(0);
    }
    let size = bytes.len() as u32;
    put32(&mut bytes, 128, size);
    bytes
}
fn index(bytes: Vec<u8>) -> anyhow::Result<ResourceIndex> {
    ResourceIndex::new(Source::memory(bytes))
}

#[test]
fn header_groups_variants_and_reference_queries() {
    let resource = index(fixture(ResType::STRING, b"hello")).unwrap();
    assert_eq!(resource.header().version.len(), 128);
    assert_eq!(resource.header().version_text(), "Restool 1.0");
    assert_eq!(resource.header().file_size as u64, resource.source().len());
    assert_eq!(resource.header().limit_key_config_count, 2);
    assert_eq!(
        resource.groups()[1].range,
        ByteRange {
            offset: 148,
            length: 20
        }
    );
    assert_eq!(
        resource.groups()[1].id_set_range,
        ByteRange {
            offset: 184,
            length: 16
        }
    );
    let mapping = resource.mappings(0).unwrap().next().unwrap().unwrap();
    assert_eq!(mapping.id, 0x12345678);
    assert_eq!(mapping.offset, 200);
    let variants = resource.variants(mapping.id).unwrap();
    assert_eq!(variants.len(), 2);
    assert_eq!(variants[0].limit_key, "base");
    assert_eq!(variants[1].limit_key, "en");
    assert_eq!(variants[0].name_raw, b"title");
    assert_eq!(variants[0].data().unwrap().as_string(), "hello");
    assert_eq!(variants[1].data().unwrap().as_string(), "second");
    assert_eq!(
        resource
            .find(&IndexString::new("$string:title"))
            .unwrap()
            .len(),
        2
    );
    assert!(
        resource
            .find(&IndexString::new("$media:title"))
            .unwrap()
            .is_empty()
    );
    assert!(
        resource
            .find(&IndexString::new("title"))
            .unwrap()
            .is_empty()
    );
    assert!(resource.variants(42).unwrap().is_empty());
    assert!(resource.mapping(2, 0).is_err());
    assert!(resource.mapping(0, 1).is_err());
}

#[test]
fn legacy_size_excludes_its_own_word_but_range_includes_it() {
    let bytes = fixture(ResType::STRING, b"hello");
    // 8 bytes type/id + 2+6 value + 2+6 name = 24, record spans 28.
    assert_eq!(u32::from_le_bytes(bytes[200..204].try_into().unwrap()), 24);
    let resource = index(bytes.clone()).unwrap();
    let items = resource.variants(0x12345678).unwrap();
    assert_eq!(
        items[0].range,
        ByteRange {
            offset: 200,
            length: 28
        }
    );
    assert_eq!(
        items[1].range.offset,
        items[0].range.offset + items[0].range.length
    );
    assert_eq!(items[0].data().unwrap().as_string(), "hello");
    assert_eq!(items[1].data().unwrap().as_string(), "second");
    // Reject the former erroneous total-length encoding, underflow and overflow.
    for size in [0, 23, 25, 28, u32::MAX] {
        let mut corrupt = bytes.clone();
        put32(&mut corrupt, 200, size);
        assert!(index(corrupt).unwrap().items().next().unwrap().is_err());
    }
}

struct Tracking {
    bytes: Vec<u8>,
    reads: Rc<RefCell<Vec<ByteRange>>>,
}
impl ByteSource for Tracking {
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        self.reads.borrow_mut().push(ByteRange {
            offset,
            length: output.len() as u64,
        });
        self.bytes.read_exact_at(offset, output)
    }
}
#[test]
fn opening_and_metadata_do_not_materialize_payloads() {
    let reads = Rc::new(RefCell::new(Vec::new()));
    let resource = ResourceIndex::new(Source::new(Tracking {
        bytes: fixture(ResType::STRING, &vec![b'a'; 40_000]),
        reads: reads.clone(),
    }))
    .unwrap();
    assert!(reads.borrow().iter().all(|r| r.offset + r.length <= 200));
    let item = resource.items().next().unwrap().unwrap();
    assert_eq!(item.data_range.length, 40_001); // unsigned u16, unlike Kotlin's signed-short conversion.
    assert!(
        reads
            .borrow()
            .iter()
            .all(|r| r.offset + r.length <= item.data_range.offset
                || r.offset >= item.data_range.offset + item.data_range.length)
    );
    assert_eq!(item.data().unwrap().raw.len(), 40_000);
    assert!(reads.borrow().contains(&item.data_range));
}

#[test]
fn key_descriptions_preserve_known_and_unknown_values() {
    let key = |kind, value| KeyParam::from_raw((u64::from(value) << 32) | u64::from(kind));
    let params = [
        key(7u32, 460u32),
        key(8, 1),
        key(0, 0x7a68),
        key(1, 0x434e),
        key(2, 320),
        key(3, 0),
        key(4, 7),
        key(6, 0),
    ];
    assert_eq!(
        limit_key(&params),
        "mcc460_mnc1-zh_CN-xldpi-vertical-2in1-dark"
    );
    let unknown = key(99, 0xfedcba98);
    assert_eq!(unknown.raw, 0xfedcba9800000063);
    assert_eq!(unknown.description(), "t99v4275878552");
    for (kind, value, text) in [
        (4, 99, "device99"),
        (2, 999, "dpi999"),
        (5, 1, "t5v1"),
        (9, 2, "t9v2"),
        (10, 3, "t10v3"),
        (3, 1, "horizontal"),
        (6, 1, "light"),
    ] {
        assert_eq!(key(kind, value).description(), text);
    }
}

#[test]
fn type_constants_and_index_strings() {
    for (value, name) in [
        (0, "ELEMENT"),
        (6, "RAW"),
        (8, "INTEGER"),
        (9, "STRING"),
        (10, "STRARRAY"),
        (11, "INTARRAY"),
        (12, "BOOLEAN"),
        (14, "COLOR"),
        (15, "ID"),
        (16, "THEME"),
        (17, "PLURAL"),
        (18, "FLOAT"),
        (19, "MEDIA"),
        (20, "PROF"),
        (21, "PATTERN"),
        (23, "SYMBOL"),
        (24, "RES"),
        (999, "UNKNOWN999"),
    ] {
        assert_eq!(ResType(value).name(), name);
    }
    for (raw, kind) in [
        ("$media:icon", Some(ResType::MEDIA)),
        ("$string:label", Some(ResType::STRING)),
        ("$color:background", Some(ResType::COLOR)),
        ("$other:item", None),
    ] {
        let reference = IndexString::new(raw);
        assert_eq!(reference.raw, raw);
        assert_eq!(reference.res_type, kind);
    }
}

#[test]
fn raw_strings_colors_and_arrays() {
    let color = ResourceData::new(ResType::COLOR, b"#12345678".to_vec()).unwrap();
    assert_eq!(color.value, ResourceValue::Color("#12345678".into()));
    let array = ResourceData::new(
        ResType::STRARRAY,
        vec![3, 0, b'o', b'n', b'e', 0, 0, 0, 0, 2, 0, 0xc3, 0xa9, 0],
    )
    .unwrap();
    assert_eq!(
        array.value,
        ResourceValue::StringArray(vec!["one".into(), "".into(), "é".into()])
    );
    assert_eq!(array.as_string(), "[one, , é]");
    let invalid_utf8 = ResourceData::new(ResType(777), vec![0xff]).unwrap();
    assert_eq!(invalid_utf8.raw, [0xff]);
    assert_eq!(invalid_utf8.as_string(), "�");
    for bytes in [vec![1], vec![10, 0, b'a', 0], vec![1, 0, b'a', b'b']] {
        assert!(ResourceData::new(ResType::STRARRAY, bytes).is_err());
    }
}

#[test]
fn media_association_distinguishes_missing_and_invalid_paths() {
    let resource = index(fixture(
        ResType::MEDIA,
        b"entry/resources/base/media/icon.png",
    ))
    .unwrap();
    let item = resource.items().next().unwrap().unwrap();
    let found = item
        .media_association("entry", |path| path == "resources/base/media/icon.png")
        .unwrap();
    assert_eq!(found.status, MediaStatus::Found);
    assert_eq!(found.path.as_deref(), Some("resources/base/media/icon.png"));
    assert_eq!(
        item.media_association("entry", |_| false).unwrap().status,
        MediaStatus::Missing
    );
    assert_eq!(
        item.media_association("other", |_| panic!())
            .unwrap()
            .status,
        MediaStatus::ModuleMismatch
    );
    let invalid = index(fixture(ResType::MEDIA, b"entry/../secret")).unwrap();
    assert_eq!(
        invalid
            .items()
            .next()
            .unwrap()
            .unwrap()
            .media_association("entry", |_| panic!())
            .unwrap()
            .status,
        MediaStatus::InvalidPath
    );
    let string = index(fixture(ResType::STRING, b"entry/file")).unwrap();
    assert_eq!(
        string
            .items()
            .next()
            .unwrap()
            .unwrap()
            .media_association("entry", |_| panic!())
            .unwrap()
            .status,
        MediaStatus::NotMedia
    );
}

#[test]
fn malformed_counts_offsets_sizes_and_terminators_are_errors() {
    for (offset, value) in [
        (128, 1),
        (132, u32::MAX),
        (156, u32::MAX),
        (172, u32::MAX),
        (140, 170),
    ] {
        let mut bytes = fixture(ResType::STRING, b"hello");
        put32(&mut bytes, offset, value);
        assert!(index(bytes).is_err(), "offset {offset}");
    }
    for (offset, value) in [(180, 136), (180, u32::MAX), (200, 1), (208, 42)] {
        let mut bytes = fixture(ResType::STRING, b"hello");
        put32(&mut bytes, offset, value);
        let resource = index(bytes).unwrap();
        assert!(resource.items().next().unwrap().is_err(), "offset {offset}");
    }
    let mut bytes = fixture(ResType::STRING, b"hello");
    bytes[219] = 1;
    let resource = index(bytes).unwrap();
    let item = resource.items().next().unwrap().unwrap();
    assert!(item.data().is_err());
    let mut bytes = fixture(ResType::STRING, b"hello");
    bytes[227] = 1;
    assert!(index(bytes).unwrap().items().next().unwrap().is_err());
    for length in 0..136 {
        assert!(index(vec![0; length]).is_err());
    }
}

#[test]
fn unsupported_v2_version_is_explicit_instead_of_misparsed() {
    let mut bytes = fixture(ResType::STRING, b"hello");
    bytes[..9].copy_from_slice(b"RestoolV2");
    let error = index(bytes).unwrap_err().to_string();
    assert!(error.contains("unsupported") && error.contains("RestoolV2"));
}

/// Read an optional, caller-provided real corpus without embedding private bytes.
#[test]
#[ignore = "requires ABCDE_RESOURCE_INDEX pointing to a private resources.index"]
fn private_corpus_probe() {
    let path = std::env::var("ABCDE_RESOURCE_INDEX").expect("set ABCDE_RESOURCE_INDEX");
    let bytes = std::fs::read(path).unwrap();
    let resource = index(bytes).unwrap();
    let mut count = 0;
    for item in resource.items() {
        item.unwrap().data().unwrap();
        count += 1;
    }
    assert!(count > 0);
}
