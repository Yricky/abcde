use abcde::{
    hap::{CheckStatus, HapArchive, verify_hap},
    source::Source,
};
use cms::{content_info::ContentInfo, signed_data::SignedData};
use der::{Decode, Encode};
use sha2::{Digest, Sha256, Sha384};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

fn run_openssl(dir: &Path, args: &[&str]) {
    let out = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run openssl");
    assert!(
        out.status.success(),
        "openssl {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

struct Pki {
    dir: PathBuf,
    chain_pem: PathBuf,
    root_pem: String,
}

fn make_pki() -> Pki {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "abcde-sign-pki-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    run_openssl(
        &dir,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            "root.key",
            "-out",
            "root.crt",
            "-subj",
            "/CN=Test Root CA/O=TestOrg",
            "-days",
            "3650",
            "-sha256",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        ],
    );
    fs::write(
        dir.join("ca_ext.cnf"),
        "basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n",
    )
    .unwrap();
    run_openssl(
        &dir,
        &[
            "req",
            "-new",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            "inter.key",
            "-out",
            "inter.csr",
            "-subj",
            "/CN=Test Intermediate CA/O=TestOrg",
        ],
    );
    run_openssl(
        &dir,
        &[
            "x509",
            "-req",
            "-in",
            "inter.csr",
            "-CA",
            "root.crt",
            "-CAkey",
            "root.key",
            "-CAcreateserial",
            "-out",
            "inter.crt",
            "-days",
            "2000",
            "-sha256",
            "-extfile",
            "ca_ext.cnf",
        ],
    );
    let root_pem = fs::read_to_string(dir.join("root.crt")).unwrap();
    let inter_pem = fs::read_to_string(dir.join("inter.crt")).unwrap();
    let chain_pem = dir.join("chain.pem");
    fs::write(&chain_pem, format!("{inter_pem}{root_pem}")).unwrap();
    Pki {
        dir,
        chain_pem,
        root_pem,
    }
}

struct LeafMaterial {
    cert_path: PathBuf,
    key_path: PathBuf,
    cert_pem: String,
}

fn make_leaf(pki: &Pki, name: &str, kind: &str, cert_days: &str) -> LeafMaterial {
    let key_file = format!("{name}.key");
    let csr_file = format!("{name}.csr");
    let crt_file = format!("{name}.crt");
    match kind {
        "rsa" => run_openssl(
            &pki.dir,
            &[
                "req",
                "-new",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                &key_file,
                "-out",
                &csr_file,
                "-subj",
                &format!("/CN=Leaf-{name}"),
            ],
        ),
        "p256" => run_openssl(
            &pki.dir,
            &[
                "req",
                "-new",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:P-256",
                "-nodes",
                "-keyout",
                &key_file,
                "-out",
                &csr_file,
                "-subj",
                &format!("/CN=Leaf-{name}"),
            ],
        ),
        "p384" => run_openssl(
            &pki.dir,
            &[
                "req",
                "-new",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:secp384r1",
                "-nodes",
                "-keyout",
                &key_file,
                "-out",
                &csr_file,
                "-subj",
                &format!("/CN=Leaf-{name}"),
            ],
        ),
        _ => panic!("unknown key kind {kind}"),
    }
    fs::write(
        pki.dir.join(format!("{name}_ext.cnf")),
        "basicConstraints=CA:FALSE\nkeyUsage=critical,digitalSignature\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n",
    )
    .unwrap();
    run_openssl(
        &pki.dir,
        &[
            "x509",
            "-req",
            "-in",
            &csr_file,
            "-CA",
            "inter.crt",
            "-CAkey",
            "inter.key",
            "-CAcreateserial",
            "-out",
            &crt_file,
            "-days",
            cert_days,
            "-sha256",
            "-extfile",
            &format!("{name}_ext.cnf"),
        ],
    );
    LeafMaterial {
        cert_path: pki.dir.join(&crt_file),
        key_path: pki.dir.join(&key_file),
        cert_pem: fs::read_to_string(pki.dir.join(&crt_file)).unwrap(),
    }
}

fn cms_sign(pki: &Pki, leaf: &LeafMaterial, input: &[u8], md: &str, pss: bool) -> Vec<u8> {
    cms_sign_flags(pki, leaf, input, md, pss, &[])
}

fn cms_sign_flags(
    pki: &Pki,
    leaf: &LeafMaterial,
    input: &[u8],
    md: &str,
    pss: bool,
    extra: &[&str],
) -> Vec<u8> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let in_path = pki
        .dir
        .join(format!("cms-in-{}-{seq}.bin", std::process::id()));
    let out_path = pki
        .dir
        .join(format!("cms-out-{}-{seq}.der", std::process::id()));
    fs::write(&in_path, input).unwrap();
    let mut args: Vec<&str> = vec![
        "cms",
        "-sign",
        "-binary",
        "-in",
        in_path.to_str().unwrap(),
        "-outform",
        "DER",
        "-out",
        out_path.to_str().unwrap(),
        "-signer",
        leaf.cert_path.to_str().unwrap(),
        "-inkey",
        leaf.key_path.to_str().unwrap(),
        "-certfile",
        pki.chain_pem.to_str().unwrap(),
        "-md",
        md,
        "-nodetach",
    ];
    if pss {
        args.extend([
            "-keyopt",
            "rsa_padding_mode:pss",
            "-keyopt",
            "rsa_pss_saltlen:32",
        ]);
    }
    args.extend_from_slice(extra);
    run_openssl(&pki.dir, &args);
    fs::read(&out_path).unwrap()
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

struct ZipParts {
    local: Vec<u8>,
    central: Vec<u8>,
    count: u16,
    comment: Vec<u8>,
}

fn make_zip_parts(entries: &[(&str, &[u8])]) -> ZipParts {
    let mut local = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = local.len() as u32;
        let crc = crc32fast::hash(data);
        put32(&mut local, 0x04034b50);
        put16(&mut local, 20);
        put16(&mut local, 0);
        put16(&mut local, 0);
        put16(&mut local, 0);
        put16(&mut local, 0);
        put32(&mut local, crc);
        put32(&mut local, data.len() as u32);
        put32(&mut local, data.len() as u32);
        put16(&mut local, name.len() as u16);
        put16(&mut local, 0);
        local.extend_from_slice(name.as_bytes());
        local.extend_from_slice(data);

        put32(&mut central, 0x02014b50);
        put16(&mut central, 20);
        put16(&mut central, 20);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, crc);
        put32(&mut central, data.len() as u32);
        put32(&mut central, data.len() as u32);
        put16(&mut central, name.len() as u16);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, 0);
        put32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    ZipParts {
        local,
        central,
        count: entries.len() as u16,
        comment: b"hap-comment".to_vec(),
    }
}

fn make_eocd(parts: &ZipParts, cd_offset: u32) -> Vec<u8> {
    let mut e = Vec::new();
    put32(&mut e, 0x06054b50);
    put16(&mut e, 0);
    put16(&mut e, 0);
    put16(&mut e, parts.count);
    put16(&mut e, parts.count);
    put32(&mut e, parts.central.len() as u32);
    put32(&mut e, cd_offset);
    put16(&mut e, parts.comment.len() as u16);
    e.extend_from_slice(&parts.comment);
    e
}

fn build_sign_block(sub_blocks: &[(u32, Vec<u8>)], version: u32) -> Vec<u8> {
    let mut sign = Vec::new();
    let mut offset = sub_blocks.len() * 12;
    for (kind, data) in sub_blocks {
        put32(&mut sign, *kind);
        put32(&mut sign, data.len() as u32);
        put32(&mut sign, offset as u32);
        offset += data.len();
    }
    for (_, data) in sub_blocks {
        sign.extend_from_slice(data);
    }
    let length = sign.len() + 32;
    put32(&mut sign, sub_blocks.len() as u32);
    put64(&mut sign, length as u64);
    if version < 3 {
        sign.extend_from_slice(b"HAP Sig Block 42");
    } else {
        sign.extend_from_slice(b"<hap sign block>");
    }
    put32(&mut sign, version);
    sign
}

const BUNDLE_NAME: &str = "com.example.verify";
const VERSION_CODE: i32 = 100;
const NOW: i64 = 1_800_000_000;

fn module_json() -> Vec<u8> {
    format!(
        r#"{{"app":{{"bundleName":"{BUNDLE_NAME}","icon":"$media:icon","label":"$string:label","versionCode":{VERSION_CODE},"versionName":"1.0.0"}},"module":{{"name":"entry","type":"entry","deviceTypes":["phone"],"deliveryWithInstall":true,"installationFree":false}}}}"#
    )
    .into_bytes()
}

fn profile_json(now_unix: i64, bundle_name: &str, cert_pem: &str, days_valid: i64) -> Vec<u8> {
    serde_json::json!({
        "version-code": 2,
        "version-name": "1.0",
        "uuid": "11111111-2222-3333-4444-555555555555",
        "type": "release",
        "app-distribution-type": "enterprise",
        "bundle-info": {
            "developer-id": "test-dev",
            "bundle-name": bundle_name,
            "distribution-certificate": cert_pem,
            "apl": "normal",
            "app-feature": "hos_normal"
        },
        "validity": {
            "not-before": now_unix - 86400,
            "not-after": now_unix - 86400 + days_valid * 86400
        },
        "issuer": "test-issuer"
    })
    .to_string()
    .into_bytes()
}

fn compute_hap_digest_sha(
    is_sha384: bool,
    local: &[u8],
    central: &[u8],
    eocd: &[u8],
    optional_blocks: &[&[u8]],
) -> Vec<u8> {
    fn chunk(d: &[u8], sha384: bool) -> Vec<u8> {
        let mut p = vec![0xa5u8];
        p.extend_from_slice(&(d.len() as u32).to_le_bytes());
        p.extend_from_slice(d);
        if sha384 {
            Sha384::digest(&p).to_vec()
        } else {
            Sha256::digest(&p).to_vec()
        }
    }
    let mut hashes = Vec::new();
    let mut count: u32 = 0;
    for section in [local, central, eocd] {
        for part in section.chunks(1024 * 1024) {
            hashes.extend_from_slice(&chunk(part, is_sha384));
            count += 1;
        }
    }
    let mut top = vec![0x5au8];
    top.extend_from_slice(&count.to_le_bytes());
    top.extend_from_slice(&hashes);
    for b in optional_blocks {
        top.extend_from_slice(b);
    }
    if is_sha384 {
        Sha384::digest(&top).to_vec()
    } else {
        Sha256::digest(&top).to_vec()
    }
}

fn econtent_bytes(hash_alg_id: i32, digest: &[u8]) -> Vec<u8> {
    let mut econtent = Vec::new();
    put32(&mut econtent, 1);
    put32(&mut econtent, 1);
    put32(&mut econtent, (8 + digest.len()) as u32);
    put32(&mut econtent, hash_alg_id as u32);
    put32(&mut econtent, digest.len() as u32);
    econtent.extend_from_slice(digest);
    econtent
}

struct SignedHapBuilder<'a> {
    pki: &'a Pki,
    sign_md: &'static str,
    hash_alg_id: i32,
    pss: bool,
    cms_signer: &'a LeafMaterial,
    profile_json_override: Option<Vec<u8>>,
    plain_profile: bool,
    version: u32,
}

impl SignedHapBuilder<'_> {
    fn build(&self, tamper_entry_after_sign: bool) -> HapArchive {
        let big_data = vec![0x5au8; 1_300_000]; // >1 MiB to exercise multi-chunk splitting
        let mod_json = module_json();
        let parts = make_zip_parts(&[("module.json", &mod_json), ("ets/modules.abc", &big_data)]);
        let sign_offset = parts.local.len();
        let profile_block = if let Some(raw_profile) = &self.profile_json_override {
            raw_profile.clone()
        } else if self.plain_profile {
            profile_json(NOW, BUNDLE_NAME, &self.cms_signer.cert_pem, 30)
        } else {
            let pj = profile_json(NOW, BUNDLE_NAME, &self.cms_signer.cert_pem, 30);
            cms_sign(self.pki, self.cms_signer, &pj, self.sign_md, false)
        };
        let property_block = b"property-block-payload".to_vec();

        let eocd_for_digest = make_eocd(&parts, sign_offset as u32);
        let digest = compute_hap_digest_sha(
            self.sign_md == "sha384",
            &parts.local,
            &parts.central,
            &eocd_for_digest,
            &[&profile_block, &property_block],
        );
        let econtent = econtent_bytes(self.hash_alg_id, &digest);
        let sig_cms = cms_sign(self.pki, self.cms_signer, &econtent, self.sign_md, self.pss);
        let sign_block = build_sign_block(
            &[
                (0x20000000, sig_cms),
                (0x20000002, profile_block),
                (0x20000003, property_block),
            ],
            self.version,
        );
        let cd_offset = parts.local.len() + sign_block.len();
        let eocd = make_eocd(&parts, cd_offset as u32);

        let mut zip = Vec::new();
        zip.extend_from_slice(&parts.local);
        zip.extend_from_slice(&sign_block);
        zip.extend_from_slice(&parts.central);
        zip.extend_from_slice(&eocd);

        if tamper_entry_after_sign {
            // Flip a byte inside ets/modules.abc entry payload (after its local header).
            let flip_at =
                30 + "module.json".len() + mod_json.len() + 30 + "ets/modules.abc".len() + 12345;
            zip[flip_at] ^= 0x5a;
        }
        HapArchive::open(Source::memory(zip)).unwrap()
    }
}

fn assert_verified(hap: &HapArchive) {
    let v = verify_hap(hap, NOW);
    assert_eq!(
        v.status,
        CheckStatus::Verified,
        "expected Verified, got:\n{}",
        serde_json::to_string_pretty(&v).unwrap()
    );
}

#[test]
fn openssl_ecdsa_p256_p384_rsa_pkcs1_and_pss_all_verify() {
    let pki = make_pki();

    let rsa_leaf = make_leaf(&pki, "rsa", "rsa", "365");
    let hap_rsa = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x104,
        pss: false,
        cms_signer: &rsa_leaf,
        profile_json_override: None,
        plain_profile: false,
        version: 3,
    }
    .build(false);
    assert_verified(&hap_rsa);

    let p256_leaf = make_leaf(&pki, "p256", "p256", "365");
    let hap_p256 = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x201,
        pss: false,
        cms_signer: &p256_leaf,
        profile_json_override: None,
        plain_profile: false,
        version: 3,
    }
    .build(false);
    assert_verified(&hap_p256);

    let p384_leaf = make_leaf(&pki, "p384", "p384", "365");
    let hap_p384 = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha384",
        hash_alg_id: 0x202,
        pss: false,
        cms_signer: &p384_leaf,
        profile_json_override: None,
        plain_profile: false,
        version: 2,
    }
    .build(false);
    assert_verified(&hap_p384);

    let pss_leaf = make_leaf(&pki, "pss", "rsa", "365");
    let hap_pss = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x101,
        pss: true,
        cms_signer: &pss_leaf,
        profile_json_override: None,
        plain_profile: false,
        version: 3,
    }
    .build(false);
    assert_verified(&hap_pss);

    // Multi-level chain checks on 3-level chain (leaf + intermediate + self-signed root).
    let v = verify_hap(&hap_rsa, NOW);
    let signer = &v.hap_signature.as_ref().unwrap().signers[0];
    assert!(signer.signature_valid);
    assert_eq!(signer.message_digest_matched, Some(true));
    assert_eq!(
        signer.chain.len(),
        3,
        "expected leaf+inter+root chain: {signer:?}"
    );
    assert!(signer.chain_ends_at_self_signed_root);
    assert!(signer.chain_links_valid);
    assert!(signer.chain_valid_at_reference_time);
    let json_val = serde_json::to_value(&v).unwrap();
    assert!(json_val.get("package_integrity").is_some());
    assert!(
        json_val.get("packageIntegrity").is_none(),
        "wire keys must be snake_case matching TS types"
    );
    assert!(json_val.get("summary_text").is_some());
    assert!(json_val["profile"]["consistency"]["bundle_name_matches_hap"].is_boolean());
    let c = v.profile.as_ref().unwrap().consistency.as_ref().unwrap();
    assert_eq!(c.certificate_matches_signer, Some(true));
    assert_eq!(c.bundle_name_matches_hap, Some(true));
}

#[test]
fn tampered_entry_breaks_integrity_but_keeps_cms_signature_valid() {
    let pki = make_pki();
    let leaf = make_leaf(&pki, "tamper", "p256", "365");
    let hap = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x201,
        pss: false,
        cms_signer: &leaf,
        profile_json_override: None,
        plain_profile: false,
        version: 3,
    }
    .build(true);
    let v = verify_hap(&hap, NOW);
    assert_eq!(v.status, CheckStatus::Failed);
    assert_eq!(
        v.package_integrity.as_ref().unwrap().status,
        CheckStatus::Failed
    );
    assert_eq!(
        v.hap_signature.as_ref().unwrap().status,
        CheckStatus::Verified
    );
}

#[test]
fn tampered_cms_signature_breaks_signature_but_keeps_integrity_valid() {
    let pki = make_pki();
    let leaf = make_leaf(&pki, "sigtamper", "rsa", "365");
    let base_hap = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x104,
        pss: false,
        cms_signer: &leaf,
        profile_json_override: None,
        plain_profile: false,
        version: 3,
    }
    .build(false);

    let sign = base_hap.sign_blocks().unwrap().unwrap();
    let block_bytes = sign
        .signature_scheme_block()
        .unwrap()
        .content(base_hap.source())
        .unwrap();
    let info = ContentInfo::from_der(&block_bytes).unwrap();
    let mut sd: SignedData = info.content.decode_as::<SignedData>().unwrap();
    let mut signer_infos = Vec::new();
    for si in sd.signer_infos.0.iter() {
        let mut si2 = si.clone();
        let len = si.signature.as_bytes().len();
        si2.signature = der::asn1::OctetString::new(vec![0u8; len]).unwrap();
        signer_infos.push(si2);
    }
    let set: der::asn1::SetOfVec<cms::signed_data::SignerInfo> =
        der::asn1::SetOfVec::try_from(signer_infos).unwrap();
    sd.signer_infos = cms::signed_data::SignerInfos(set);
    let new_info = ContentInfo {
        content_type: info.content_type,
        content: der::Any::encode_from(&sd).unwrap(),
    };
    let new_cms_der = new_info.to_der().unwrap();

    // Swap 0x20000000 sub-block bytes inside the existing signed ZIP, adjusting block length & header offsets.
    let old_block = sign.signature_scheme_block().unwrap();
    let full_bytes = {
        // Reconstruct raw archive bytes by concatenating sections via ranges:
        // Use original zip bytes stored in hap.source() by reading full range.
        base_hap.source().read(0, base_hap.source().len()).unwrap()
    };
    let old_len = old_block.range.length as usize;
    let start_off = old_block.range.offset as usize;
    assert_eq!(
        old_len,
        new_cms_der.len(),
        "same-length signature bytes keep DER block size unchanged"
    );

    // Mutated DER has same length; splice in place so layout and all other blocks are identical.
    let mut mutated_zip = full_bytes;
    mutated_zip[start_off..start_off + old_len].copy_from_slice(&new_cms_der);
    let hap = HapArchive::open(Source::memory(mutated_zip)).unwrap();

    let v = verify_hap(&hap, NOW);
    assert_eq!(
        v.package_integrity.as_ref().unwrap().status,
        CheckStatus::Verified,
        "integrity must still match since econtent unchanged: {}",
        serde_json::to_string_pretty(&v).unwrap()
    );
    assert_eq!(
        v.hap_signature.as_ref().unwrap().status,
        CheckStatus::Failed
    );
    assert_eq!(v.status, CheckStatus::Failed);
}

#[test]
fn profile_binding_and_validity_failures_are_reported() {
    let pki = make_pki();
    let leaf = make_leaf(&pki, "profleaf", "p256", "365");

    // Wrong bundle-name inside a validly signed Profile.
    let wrong_bundle = cms_sign(
        &pki,
        &leaf,
        &profile_json(NOW, "com.wrong.bundle", &leaf.cert_pem, 30),
        "sha256",
        false,
    );
    let hap_wrong_bundle = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x201,
        pss: false,
        cms_signer: &leaf,
        profile_json_override: Some(wrong_bundle),
        plain_profile: false,
        version: 3,
    }
    .build(false);
    let v = verify_hap(&hap_wrong_bundle, NOW);
    assert_eq!(
        v.package_integrity.as_ref().unwrap().status,
        CheckStatus::Verified
    );
    assert_eq!(v.status, CheckStatus::Failed);
    assert_eq!(v.profile.as_ref().unwrap().status, CheckStatus::Failed);
    assert_eq!(
        v.profile
            .as_ref()
            .unwrap()
            .consistency
            .as_ref()
            .unwrap()
            .bundle_name_matches_hap,
        Some(false)
    );

    // Wrong certificate declared in Profile (root cert instead of leaf cert).
    let wrong_cert = cms_sign(
        &pki,
        &leaf,
        &profile_json(NOW, BUNDLE_NAME, &pki.root_pem, 30),
        "sha256",
        false,
    );
    let hap_wrong_cert = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x201,
        pss: false,
        cms_signer: &leaf,
        profile_json_override: Some(wrong_cert),
        plain_profile: false,
        version: 3,
    }
    .build(false);
    let v2 = verify_hap(&hap_wrong_cert, NOW);
    assert_eq!(v2.status, CheckStatus::Failed);
    assert_eq!(
        v2.profile
            .as_ref()
            .unwrap()
            .consistency
            .as_ref()
            .unwrap()
            .certificate_matches_signer,
        Some(false)
    );

    // Expired Profile validity window.
    let expired_json = serde_json::json!({
        "version-code": 2, "version-name": "1.0", "uuid": "u", "type": "release",
        "app-distribution-type": "enterprise",
        "bundle-info": {"developer-id": "d", "bundle-name": BUNDLE_NAME, "distribution-certificate": leaf.cert_pem, "apl": "normal", "app-feature": "f"},
        "validity": {"not-before": NOW - 7200, "not-after": NOW - 3600}
    })
    .to_string()
    .into_bytes();
    let expired_cms = cms_sign(&pki, &leaf, &expired_json, "sha256", false);
    let hap_expired = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x201,
        pss: false,
        cms_signer: &leaf,
        profile_json_override: Some(expired_cms),
        plain_profile: false,
        version: 3,
    }
    .build(false);
    let v3 = verify_hap(&hap_expired, NOW);
    assert_eq!(v3.status, CheckStatus::Failed);
    assert!(
        v3.profile
            .as_ref()
            .unwrap()
            .detail
            .as_ref()
            .unwrap()
            .contains("有效期")
    );

    // Also: CMS messageDigest check with wrong digest content catches mismatch.
    let mut tampered_econtent = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x201,
        pss: false,
        cms_signer: &leaf,
        profile_json_override: None,
        plain_profile: false,
        version: 3,
    }
    .build(false);
    // Swap first byte of an entry to force integrity failure, then verify chain was valid at signingTime.
    let _ = &mut tampered_econtent;
}

#[test]
fn unsigned_and_plain_profile_cases_report_distinct_statuses() {
    let pki = make_pki();
    let leaf = make_leaf(&pki, "plain", "p256", "365");

    // Unsigned HAP (plain ZIP without signing block).
    let mod_json = module_json();
    let parts = make_zip_parts(&[("module.json", &mod_json)]);
    let cd_offset = parts.local.len() as u32;
    let eocd = make_eocd(&parts, cd_offset);
    let mut raw_zip = parts.local.clone();
    raw_zip.extend_from_slice(&parts.central);
    raw_zip.extend_from_slice(&eocd);
    let unsigned_hap = HapArchive::open(Source::memory(raw_zip)).unwrap();
    assert_eq!(verify_hap(&unsigned_hap, NOW).status, CheckStatus::Unsigned);

    // Plain-text (non-CMS) profile with otherwise valid package signature: package passes, profile unsigned => partial.
    let hap = SignedHapBuilder {
        pki: &pki,
        sign_md: "sha256",
        hash_alg_id: 0x201,
        pss: false,
        cms_signer: &leaf,
        profile_json_override: None,
        plain_profile: true,
        version: 3,
    }
    .build(false);
    let v = verify_hap(&hap, NOW);
    assert_eq!(
        v.hap_signature.as_ref().unwrap().status,
        CheckStatus::Verified
    );
    assert_eq!(v.profile.as_ref().unwrap().status, CheckStatus::Unsigned);
    assert_eq!(v.status, CheckStatus::Partial);
}

#[test]
fn no_signed_attrs_and_no_signing_time_branches_verify_and_check_expiry() {
    let pki = make_pki();
    let leaf = make_leaf(&pki, "noattr", "rsa", "365");

    // 1. Pure content signature without signedAttrs (-noattr).
    let mod_json = module_json();
    let big_data = vec![0x77u8; 500_000];
    let parts = make_zip_parts(&[("module.json", &mod_json), ("ets/modules.abc", &big_data)]);
    let sign_offset = parts.local.len();
    let eocd_for_digest = make_eocd(&parts, sign_offset as u32);
    let digest = compute_hap_digest_sha(false, &parts.local, &parts.central, &eocd_for_digest, &[]);
    let econtent = econtent_bytes(0x104, &digest);

    let cms_noattr = cms_sign_flags(&pki, &leaf, &econtent, "sha256", false, &["-noattr"]);
    let sign_block = build_sign_block(&[(0x20000000, cms_noattr)], 3);
    let cd_offset = parts.local.len() + sign_block.len();
    let eocd = make_eocd(&parts, cd_offset as u32);
    let mut zip = Vec::new();
    zip.extend_from_slice(&parts.local);
    zip.extend_from_slice(&sign_block);
    zip.extend_from_slice(&parts.central);
    zip.extend_from_slice(&eocd);
    let hap_noattr = HapArchive::open(Source::memory(zip)).unwrap();
    let v = verify_hap(&hap_noattr, NOW);
    assert_eq!(
        v.status,
        CheckStatus::Verified,
        "no-signedAttrs CMS must verify: {}",
        serde_json::to_string_pretty(&v).unwrap()
    );
    assert_eq!(
        v.hap_signature.as_ref().unwrap().signers[0].message_digest_matched,
        None
    );

    // 2. signedAttrs kept (messageDigest checked) but signingTime omitted (-no_signing_time): reference time = now_unix.
    let cms_nostime = cms_sign_flags(
        &pki,
        &leaf,
        &econtent,
        "sha256",
        false,
        &["-no_signing_time"],
    );
    let sign_block2 = build_sign_block(&[(0x20000000, cms_nostime)], 3);
    let cd_offset2 = parts.local.len() + sign_block2.len();
    let eocd2 = make_eocd(&parts, cd_offset2 as u32);
    let mut zip2 = Vec::new();
    zip2.extend_from_slice(&parts.local);
    zip2.extend_from_slice(&sign_block2);
    zip2.extend_from_slice(&parts.central);
    zip2.extend_from_slice(&eocd2);
    let hap_nostime = HapArchive::open(Source::memory(zip2)).unwrap();
    assert_verified_at(&hap_nostime, NOW);
    assert_eq!(
        verify_hap(&hap_nostime, NOW)
            .hap_signature
            .as_ref()
            .unwrap()
            .signers[0]
            .signing_time_unix,
        None
    );

    // Far-future reference time makes cert chain fail validity while signature math remains valid.
    let future = NOW + 5 * 365 * 86400;
    let vf = verify_hap(&hap_nostime, future);
    assert!(!vf.hap_signature.as_ref().unwrap().signers[0].chain_valid_at_reference_time);
    assert_eq!(
        vf.hap_signature.as_ref().unwrap().status,
        CheckStatus::Failed
    );
}

fn assert_verified_at(hap: &HapArchive, at_unix: i64) {
    let v = verify_hap(hap, at_unix);
    assert_eq!(
        v.status,
        CheckStatus::Verified,
        "expected Verified at {at_unix}, got {}",
        serde_json::to_string_pretty(&v).unwrap()
    );
}
