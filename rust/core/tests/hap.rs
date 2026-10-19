use abcde::{
    hap::*,
    source::{ByteSource, ReadError, Source, check_range},
};
use std::{cell::Cell, io::Write, rc::Rc};

fn put16(out: &mut Vec<u8>, x: u16) {
    out.extend(x.to_le_bytes());
}
fn put32(out: &mut Vec<u8>, x: u32) {
    out.extend(x.to_le_bytes());
}
fn put64(out: &mut Vec<u8>, x: u64) {
    out.extend(x.to_le_bytes());
}
fn zip(entries: &[(&str, &[u8], u16)], comment: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data, compression) in entries {
        let offset = out.len() as u32;
        let packed = if *compression == 8 {
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(data).unwrap();
            encoder.finish().unwrap()
        } else {
            data.to_vec()
        };
        let crc = crc32fast::hash(data);
        put32(&mut out, 0x04034b50);
        put16(&mut out, 20);
        put16(&mut out, 0x800);
        put16(&mut out, *compression);
        put32(&mut out, 0);
        put32(&mut out, crc);
        put32(&mut out, packed.len() as u32);
        put32(&mut out, data.len() as u32);
        put16(&mut out, name.len() as u16);
        put16(&mut out, 0);
        out.extend(name.as_bytes());
        out.extend(&packed);
        put32(&mut central, 0x02014b50);
        put16(&mut central, 20);
        put16(&mut central, 20);
        put16(&mut central, 0x800);
        put16(&mut central, *compression);
        put32(&mut central, 0);
        put32(&mut central, crc);
        put32(&mut central, packed.len() as u32);
        put32(&mut central, data.len() as u32);
        put16(&mut central, name.len() as u16);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, 0);
        put32(&mut central, offset);
        central.extend(name.as_bytes());
    }
    let cd_offset = out.len();
    out.extend(&central);
    put32(&mut out, 0x06054b50);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, entries.len() as u16);
    put16(&mut out, entries.len() as u16);
    put32(&mut out, central.len() as u32);
    put32(&mut out, cd_offset as u32);
    put16(&mut out, comment.len() as u16);
    out.extend(comment);
    out
}
fn signed_zip(version: u32, blocks: &[(u32, &[u8])]) -> Vec<u8> {
    let archive = zip(&[("data", b"abc", 0)], b"");
    let e = EndOfCentralDirectory::parse(&Source::memory(archive.clone())).unwrap();
    let cd = e.central_directory.offset as usize;
    let mut sign = Vec::new();
    let mut offset = blocks.len() * 12;
    for (kind, data) in blocks {
        put32(&mut sign, *kind);
        put32(&mut sign, data.len() as u32);
        put32(&mut sign, offset as u32);
        offset += (*data).len();
    }
    for (_, data) in blocks {
        sign.extend(*data);
    }
    let length = sign.len() + 32;
    put32(&mut sign, blocks.len() as u32);
    put64(&mut sign, length as u64);
    sign.extend(if version < 3 {
        b"HAP Sig Block 42"
    } else {
        b"<hap sign block>"
    });
    put32(&mut sign, version);
    let mut result = archive[..cd].to_vec();
    result.extend(&sign);
    result.extend(&archive[cd..]);
    let eocd = e.range.offset as usize + length;
    result[eocd + 16..eocd + 20].copy_from_slice(&((cd + length) as u32).to_le_bytes());
    result
}
fn open(bytes: Vec<u8>) -> HapArchive {
    HapArchive::open(Source::memory(bytes)).unwrap()
}
const CONFIG:&[u8]=br#"{"app":{"bundleName":"example","icon":"$media:icon","label":"$string:label","versionCode":1,"versionName":"1"},"module":{"name":"entry","type":"entry","deviceTypes":["phone"],"deliveryWithInstall":true,"installationFree":false}}"#;

#[test]
fn all_entries_duplicates_compression_and_streaming() {
    let hap = open(zip(
        &[
            ("same", b"first", 0),
            ("same", b"second", 8),
            ("../outside", b"safe bytes", 0),
            ("dir/", b"", 0),
        ],
        b"comment",
    ));
    assert_eq!(hap.entries().len(), 4);
    assert_eq!(hap.entries_named("same").count(), 2);
    assert_eq!(hap.read_entry(0, 20).unwrap(), b"first");
    assert_eq!(hap.read_entry(1, 20).unwrap(), b"second");
    assert_eq!(hap.read_entry(2, 20).unwrap(), b"safe bytes");
    assert!(hap.entry(3).unwrap().is_directory);
    assert_eq!(hap.eocd().comment, b"comment");
    assert!(hap.sign_blocks().unwrap().is_none());
    let mut sink = Vec::new();
    assert_eq!(hap.extract_entry(1, &mut sink, 20).unwrap(), 6);
    assert_eq!(sink, b"second");
    assert!(matches!(hap.read_entry(1, 5), Err(HapError::Limit(_))));
    assert!(hap.read_entry(9, 20).is_err());
}
#[test]
fn typed_config_defaults_unknown_fields_and_invalid_types() {
    let c = open(zip(&[(ENTRY_MODULE_JSON, CONFIG, 8)], b""))
        .config()
        .unwrap()
        .unwrap();
    assert_eq!(c.app.bundle_type, "app");
    assert!(!c.app.debug);
    assert_eq!(c.module.virtual_machine, "");
    assert!(c.module.src_entry.is_none());
    assert_eq!(c.app.icon, "$media:icon");
    assert!(
        HapConfig::parse(br#"{"app":{},"module":{}}"#)
            .unwrap_err()
            .to_string()
            .contains("missing field")
    );
    let malformed = String::from_utf8(CONFIG.to_vec())
        .unwrap()
        .replace("\"versionCode\":1", "\"versionCode\":\"wrong\"");
    assert!(HapConfig::parse(malformed.as_bytes()).is_err());
    assert!(
        open(zip(
            &[
                (ENTRY_MODULE_JSON, CONFIG, 0),
                (ENTRY_MODULE_JSON, CONFIG, 0)
            ],
            b""
        ))
        .config()
        .is_err()
    );
    assert!(open(zip(&[], b"")).config().unwrap().is_none());
}
#[test]
fn name_cache_queries() {
    let c = NameCache::parse(
        br#"{"obfName":"a","IdentifierCache":{"name":"n"},"MemberMethodCache":{"member":"m"}}"#,
    )
    .unwrap();
    assert_eq!(c.obf_name, "a");
    assert_eq!(c.identifier("name"), Some("n"));
    assert_eq!(c.member_method("member"), Some("m"));
    assert_eq!(c.identifier("missing"), None);
    assert!(NameCache::parse(br#"{"obfName":1}"#).is_err());
}
#[test]
fn eocd_boundaries_comments_and_multidisk() {
    for n in 0..22 {
        assert!(HapArchive::open(Source::memory(vec![0; n])).is_err());
    }
    let hap = open(zip(&[], &vec![b'x'; 65535]));
    assert_eq!(hap.eocd().comment.len(), 65535);
    let mut bad = zip(&[], b"x");
    bad.pop();
    assert!(HapArchive::open(Source::memory(bad)).is_err());
    let mut bad = zip(&[], b"");
    bad[4] = 1;
    assert!(matches!(
        HapArchive::open(Source::memory(bad)),
        Err(HapError::Unsupported(_))
    ));
    let mut bad = zip(&[], b"");
    bad[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(HapArchive::open(Source::memory(bad)).is_err());
}
#[test]
fn invalid_local_data_crc_and_compression() {
    let mut corrupt = zip(&[("file", b"hello", 0)], b"");
    corrupt[34] ^= 1;
    assert!(
        open(corrupt)
            .read_entry(0, 10)
            .unwrap_err()
            .to_string()
            .contains("CRC32")
    );
    let mut truncated = zip(&[("file", b"hello", 0)], b"");
    truncated[0] = 0;
    assert!(HapArchive::open(Source::memory(truncated)).is_err());
    let hap = open(zip(&[("file", b"hello", 99)], b""));
    assert_eq!(hap.entries().len(), 1);
    assert!(matches!(
        hap.read_entry(0, 10),
        Err(HapError::Unsupported(_))
    ));
    let mut oversized = zip(&[("file", b"hello", 8)], b"");
    let e = EndOfCentralDirectory::parse(&Source::memory(oversized.clone())).unwrap();
    let cd = e.central_directory.offset as usize;
    oversized[cd + 24..cd + 28].copy_from_slice(&2u32.to_le_bytes());
    assert!(
        open(oversized)
            .read_entry(0, 2)
            .unwrap_err()
            .to_string()
            .contains("exceeds declared")
    );
}
#[test]
fn sign_versions_ranges_known_blocks_and_plain_profile() {
    for version in [2, 3] {
        let hap = open(signed_zip(
            version,
            &[
                (PROFILE_BLOCK_ID, b"{\"name\":\"test\"}"),
                (PROPERTY_BLOCK_ID, b"property"),
                (0xf123, b"unknown"),
            ],
        ));
        let sign = hap.sign_blocks().unwrap().unwrap();
        assert_eq!(sign.version, version);
        assert_eq!(sign.blocks.len(), 3);
        assert_eq!(
            sign.property_block()
                .unwrap()
                .content(hap.source())
                .unwrap(),
            b"property"
        );
        assert_eq!(
            sign.profile_content(hap.source())
                .unwrap()
                .unwrap()
                .encoding,
            ProfileEncoding::Plain
        );
        assert!(sign.signature_scheme_block().is_none());
        assert_eq!(sign.check_code_sign(), CodeSignStatus::Unimplemented);
    }
}
#[test]
fn sign_invalid_ranges_and_versions() {
    let bytes = signed_zip(3, &[(PROFILE_BLOCK_ID, b"{}")]);
    let h = open(bytes.clone());
    let sign = h.sign_blocks().unwrap().unwrap();
    let mut bad = bytes.clone();
    let at = sign.header_range.offset as usize;
    bad[at + 4..at + 12].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(open(bad).sign_blocks().is_err());
    let mut bad = bytes.clone();
    let at = sign.range.offset as usize;
    bad[at + 8..at + 12].copy_from_slice(&0u32.to_le_bytes());
    assert!(open(bad).sign_blocks().is_err());
    let mut bad = bytes;
    let at = sign.header_range.offset as usize;
    bad[at + 28..at + 32].copy_from_slice(&4u32.to_le_bytes());
    assert!(matches!(
        open(bad).sign_blocks(),
        Err(HapError::Unsupported(_))
    ));
    assert!(
        parse_profile_content(b"\x30\x80broken")
            .unwrap_err()
            .to_string()
            .contains("CMS")
    );
    assert_eq!(
        parse_profile_content(b"plain profile text").unwrap().text,
        "plain profile text"
    );
    assert_eq!(parse_profile_content(b"{invalid").unwrap().text, "{invalid");
    assert!(parse_profile_content(&[0xff]).is_err());
}
fn tlv(tag: u8, body: impl AsRef<[u8]>) -> Vec<u8> {
    let body = body.as_ref();
    let mut out = vec![tag];
    if body.len() < 128 {
        out.push(body.len() as u8);
    } else {
        let bytes = (body.len() as u32).to_be_bytes();
        let p = bytes.iter().position(|&b| b != 0).unwrap();
        out.push(0x80 + (4 - p) as u8);
        out.extend(&bytes[p..]);
    }
    out.extend(body);
    out
}
fn seq(items: Vec<Vec<u8>>) -> Vec<u8> {
    tlv(0x30, items.concat())
}
fn oid(bytes: &[u8]) -> Vec<u8> {
    tlv(6, bytes)
}
fn test_certificate() -> Vec<u8> {
    let algorithm = seq(vec![
        oid(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 11]),
        tlv(5, []),
    ]);
    let name = |text: &[u8]| {
        seq(vec![tlv(
            0x31,
            seq(vec![oid(&[0x55, 4, 3]), tlv(0x0c, text)]),
        )])
    };
    let tbs = seq(vec![
        tlv(0xa0, tlv(2, [2])),
        tlv(2, [0x12, 0x34]),
        algorithm.clone(),
        name(b"Test Issuer"),
        seq(vec![
            tlv(0x17, b"260101000000Z"),
            tlv(0x17, b"270101000000Z"),
        ]),
        name(b"Test Subject"),
        seq(vec![algorithm.clone(), tlv(3, [0, 1])]),
    ]);
    seq(vec![tbs, algorithm, tlv(3, [0, 1, 2, 3])])
}
fn cms(profile: Option<&[u8]>, certificates: bool) -> Vec<u8> {
    let mut encapsulated = vec![oid(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 1])];
    if let Some(profile) = profile {
        encapsulated.push(tlv(0xa0, tlv(4, profile)));
    }
    let mut signed = vec![tlv(2, [1]), tlv(0x31, []), seq(encapsulated)];
    if certificates {
        signed.push(tlv(0xa0, test_certificate()));
    }
    signed.push(tlv(0x31, []));
    seq(vec![
        oid(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 2]),
        tlv(0xa0, seq(signed)),
    ])
}
#[test]
fn cms_profile_certificates_and_missing_content() {
    let bytes = cms(Some(b"{\"profile\":true}"), true);
    let profile = parse_profile_content(&bytes).unwrap();
    assert_eq!(profile.encoding, ProfileEncoding::CmsDer);
    assert_eq!(profile.text, "{\"profile\":true}");
    let certs = parse_certificates(&bytes).unwrap();
    assert_eq!(certs.len(), 1);
    assert_eq!(certs[0].subject, "CN=Test Subject");
    assert_eq!(certs[0].issuer, "CN=Test Issuer");
    assert_eq!(certs[0].serial_number_hex, "1234");
    assert_eq!(certs[0].version, 3);
    assert!(
        parse_profile_content(&cms(None, false))
            .unwrap_err()
            .to_string()
            .contains("no encapsulated content")
    );
    assert!(parse_certificates(&cms(None, false)).unwrap().is_empty());
    let hap = open(signed_zip(
        3,
        &[
            (PROFILE_BLOCK_ID, &bytes),
            (SIGNATURE_SCHEME_V1_BLOCK_ID, &bytes),
        ],
    ));
    let sign = hap.sign_blocks().unwrap().unwrap();
    assert_eq!(sign.certificates(hap.source()).unwrap().len(), 1);
    assert_eq!(
        sign.profile_content(hap.source()).unwrap().unwrap().text,
        profile.text
    );
}
#[test]
fn source_reads_are_bounded_and_payload_is_lazy() {
    struct Counted {
        bytes: Vec<u8>,
        read: Rc<Cell<usize>>,
        largest: Rc<Cell<usize>>,
    }
    impl ByteSource for Counted {
        fn len(&self) -> u64 {
            self.bytes.len() as u64
        }
        fn read_exact_at(&self, offset: u64, out: &mut [u8]) -> Result<(), ReadError> {
            check_range(self.len(), offset, out.len() as u64)?;
            self.read.set(self.read.get() + out.len());
            self.largest.set(self.largest.get().max(out.len()));
            out.copy_from_slice(&self.bytes[offset as usize..offset as usize + out.len()]);
            Ok(())
        }
    }
    let payload = vec![42; 2 * 1024 * 1024];
    let bytes = zip(&[("large", &payload, 0)], b"");
    let read = Rc::new(Cell::new(0));
    let largest = Rc::new(Cell::new(0));
    let hap = HapArchive::open(Source::new(Counted {
        bytes,
        read: read.clone(),
        largest: largest.clone(),
    }))
    .unwrap();
    assert!(read.get() < 70000);
    assert!(largest.get() <= 65557);
    let mut sink = std::io::sink();
    assert_eq!(
        hap.extract_entry(0, &mut sink, payload.len() as u64)
            .unwrap(),
        payload.len() as u64
    );
    assert!(largest.get() <= 65557);
}
#[test]
fn zip64_directory_metadata() {
    let normal = zip(&[("a", b"a", 0)], b"");
    let old = EndOfCentralDirectory::parse(&Source::memory(normal.clone())).unwrap();
    let mut bytes = normal[..old.range.offset as usize].to_vec();
    let z_at = bytes.len();
    put32(&mut bytes, 0x06064b50);
    put64(&mut bytes, 44);
    put16(&mut bytes, 45);
    put16(&mut bytes, 45);
    put32(&mut bytes, 0);
    put32(&mut bytes, 0);
    put64(&mut bytes, 1);
    put64(&mut bytes, 1);
    put64(&mut bytes, old.central_directory.length);
    put64(&mut bytes, old.central_directory.offset);
    put32(&mut bytes, 0x07064b50);
    put32(&mut bytes, 0);
    put64(&mut bytes, z_at as u64);
    put32(&mut bytes, 1);
    let mut eocd = normal[old.range.offset as usize..].to_vec();
    eocd[8..12].fill(0xff);
    eocd[12..20].fill(0xff);
    bytes.extend(eocd);
    let hap = open(bytes);
    assert!(hap.eocd().zip64);
    assert_eq!(hap.read_entry(0, 1).unwrap(), b"a");
}
#[test]
#[ignore = "requires ABCDE_PRIVATE_HAP outside the repository; no private output"]
fn private_hap_metadata_and_streaming() {
    use std::{
        cell::RefCell,
        fs::File,
        io::{Read, Seek, SeekFrom},
    };
    struct FileSource {
        file: RefCell<File>,
        length: u64,
    }
    impl ByteSource for FileSource {
        fn len(&self) -> u64 {
            self.length
        }
        fn read_exact_at(&self, offset: u64, out: &mut [u8]) -> Result<(), ReadError> {
            check_range(self.length, offset, out.len() as u64)?;
            let mut file = self.file.borrow_mut();
            file.seek(SeekFrom::Start(offset))
                .and_then(|_| file.read_exact(out))
                .map_err(|e| ReadError::Io(e.to_string()))
        }
    }
    let path = std::env::var("ABCDE_PRIVATE_HAP").expect("set private HAP path");
    let file = File::open(path).unwrap();
    let length = file.metadata().unwrap().len();
    let hap = HapArchive::open(Source::new(FileSource {
        file: RefCell::new(file),
        length,
    }))
    .unwrap();
    assert!(!hap.entries().is_empty());
    assert!(hap.config().unwrap().is_some());
    let sign = hap.sign_blocks().unwrap().unwrap();
    assert!(sign.profile_content(hap.source()).unwrap().is_some());
    assert!(!sign.certificates(hap.source()).unwrap().is_empty());
    let abc = hap
        .entries()
        .iter()
        .find(|e| e.name.ends_with(".abc"))
        .unwrap();
    hap.extract_entry(abc.index, &mut std::io::sink(), 1 << 32)
        .unwrap();
}

#[test]
fn hap_alignment_padding_in_zip_extra_fields() {
    fn padded(padding: &[u8]) -> Vec<u8> {
        let bytes = zip(&[("file", b"hello", 0)], b"");
        let e = EndOfCentralDirectory::parse(&Source::memory(bytes.clone())).unwrap();
        let mut result = bytes[..e.range.offset as usize].to_vec();
        result.extend(padding);
        result.extend(&bytes[e.range.offset as usize..]);
        let cd = e.central_directory.offset as usize;
        result[cd + 30..cd + 32].copy_from_slice(&(padding.len() as u16).to_le_bytes());
        let eocd = e.range.offset as usize + padding.len();
        result[eocd + 12..eocd + 16].copy_from_slice(
            &((e.central_directory.length + padding.len() as u64) as u32).to_le_bytes(),
        );
        result
    }
    for n in [1, 2, 3, 4051] {
        assert_eq!(
            open(padded(&vec![0; n])).read_entry(0, 10).unwrap(),
            b"hello"
        );
    }
    assert!(HapArchive::open(Source::memory(padded(&[1, 0, 0]))).is_err());
}

#[test]
fn ber_indefinite_cms_and_fragmented_profile() {
    let content = [
        vec![0x24, 0x80],
        tlv(4, b"{\"profile\":"),
        tlv(4, b"true}"),
        vec![0, 0],
    ]
    .concat();
    let encapsulated = seq(vec![
        oid(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 1]),
        tlv(0xa0, content),
    ]);
    let signed = [
        vec![0x30, 0x80],
        tlv(2, [1]),
        tlv(0x31, []),
        encapsulated,
        tlv(0xa0, test_certificate()),
        tlv(0x31, []),
        vec![0, 0],
    ]
    .concat();
    let bytes = [
        vec![0x30, 0x80],
        oid(&[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 2]),
        vec![0xa0, 0x80],
        signed,
        vec![0, 0, 0, 0],
    ]
    .concat();
    let profile = parse_profile_content(&bytes).unwrap();
    assert_eq!(profile.encoding, ProfileEncoding::CmsBer);
    assert_eq!(profile.text, "{\"profile\":true}");
    assert_eq!(
        parse_certificates(&bytes).unwrap()[0].subject,
        "CN=Test Subject"
    );
    let mut truncated = bytes.clone();
    truncated.pop();
    assert!(parse_profile_content(&truncated).is_err());
    let mut trailing = bytes;
    trailing.push(0);
    assert!(parse_profile_content(&trailing).is_err());
    let mut deep = [0x30, 0x80].repeat(70);
    deep.extend(tlv(2, [1]));
    deep.extend([0, 0].repeat(70));
    assert!(
        parse_profile_content(&deep)
            .unwrap_err()
            .to_string()
            .contains("depth exceeds")
    );
}

#[test]
fn truncated_deflate_stream_is_rejected_even_for_empty_payload() {
    let mut bytes = zip(&[("file", b"", 0)], b"");
    let e = EndOfCentralDirectory::parse(&Source::memory(bytes.clone())).unwrap();
    bytes[8..10].copy_from_slice(&8u16.to_le_bytes());
    let cd = e.central_directory.offset as usize;
    bytes[cd + 10..cd + 12].copy_from_slice(&8u16.to_le_bytes());
    assert!(open(bytes).read_entry(0, 0).is_err());
}
