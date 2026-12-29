//! Offline cryptographic verification for HAP CMS signatures, package chunk digests,
//! X.509 certificate chains and Profile (`.p7b`) binding.
//!
//! Pure Rust (RustCrypto curves + `num-bigint` modular exponentiation) so it compiles
//! for `wasm32-unknown-unknown` without WASI, system OpenSSL or `getrandom` imports.
//! Verification covers cryptographic/integrity consistency; device trust stores,
//! online CRL/OCSP and AppGallery ticket policies are reported as out of scope.

use super::{
    HapArchive, HapConfig, HapSignBlocks, PROFILE_BLOCK_ID, PROOF_OF_ROTATION_BLOCK_ID,
    PROPERTY_BLOCK_ID, ProfileEncoding, Source,
};
use base64::Engine;
use cms::{
    cert::CertificateChoices,
    content_info::ContentInfo,
    signed_data::{SignedData, SignerIdentifier},
};
use der::{Decode, Encode, asn1::ObjectIdentifier, asn1::OctetString};
use num_bigint::BigUint;
use p256::ecdsa::Signature as P256Signature;
use p384::ecdsa::Signature as P384Signature;
use serde::Serialize;
use sha2::{Digest, Sha256, Sha384, Sha512};
use signature::hazmat::PrehashVerifier;
use x509_cert::Certificate;
use x509_cert::attr::Attributes;
use x509_cert::spki::{AlgorithmIdentifierOwned, SubjectPublicKeyInfoOwned};

const HASH_SHA256_OID: &str = "2.16.840.1.101.3.4.2.1";
const HASH_SHA384_OID: &str = "2.16.840.1.101.3.4.2.2";
const HASH_SHA512_OID: &str = "2.16.840.1.101.3.4.2.3";
const ATTR_CONTENT_TYPE_OID: &str = "1.2.840.113549.1.9.3";
const ATTR_MESSAGE_DIGEST_OID: &str = "1.2.840.113549.1.9.4";
const ATTR_SIGNING_TIME_OID: &str = "1.2.840.113549.1.9.5";
const OID_RSA_ENCRYPTION: &str = "1.2.840.113549.1.1.1";
const OID_RSA_PSS: &str = "1.2.840.113549.1.1.10";
const OID_EC_PUBLIC_KEY: &str = "1.2.840.10045.2.1";
const OID_CURVE_P256: &str = "1.2.840.10045.3.1.7";
const OID_CURVE_P384: &str = "1.3.132.0.34";
const OID_ECDSA_SHA256: &str = "1.2.840.10045.4.3.2";
const OID_ECDSA_SHA384: &str = "1.2.840.10045.4.3.3";
const OID_ECDSA_SHA512: &str = "1.2.840.10045.4.3.4";
const OID_EXT_SKI: &str = "2.5.29.14";
const OID_EXT_BASIC_CONSTRAINTS: &str = "2.5.29.19";
const CHUNK_SIZE: u64 = 1024 * 1024;
const TRUST_NOTES: [&str; 3] = [
    "本地离线密码学验签：覆盖 HAP 分块完整性摘要、CMS 签名者签名与 messageDigest、包内证书链签名与有效期，以及 Profile CMS 签名和证书/包名/有效期一致性。",
    "不包含设备安装侧系统信任库锚定、CRL/OCSP 吊销状态或 AppGallery 票据与设备 UDID 白名单策略；根证书信任结论以 rootTrust 字段单独标注。",
    "不包含 fs-verity 代码页 Merkle 签名块（code-sign fs-verity）校验。",
];

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Verified,
    Failed,
    Partial,
    Unsigned,
    Unsupported,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HashAlg {
    Sha256,
    Sha384,
    Sha512,
}
impl HashAlg {
    fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "SHA-256",
            Self::Sha384 => "SHA-384",
            Self::Sha512 => "SHA-512",
        }
    }
    fn output_len(self) -> usize {
        match self {
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
        }
    }
    fn from_oid(oid: &ObjectIdentifier) -> Option<Self> {
        match oid.to_string().as_str() {
            HASH_SHA256_OID => Some(Self::Sha256),
            HASH_SHA384_OID => Some(Self::Sha384),
            HASH_SHA512_OID => Some(Self::Sha512),
            _ => None,
        }
    }
    /// OpenHarmony `SignatureAlgorithm` enum values stored in the eContent digest header.
    fn from_hap_sign_alg_id(id: i32) -> Option<Self> {
        match id {
            0x101 | 0x104 | 0x201 | 0x301 => Some(Self::Sha256),
            0x102 | 0x105 | 0x202 | 0x302 => Some(Self::Sha384),
            0x103 | 0x106 | 0x203 | 0x303 => Some(Self::Sha512),
            _ => None,
        }
    }
    fn hash(self, data: &[u8]) -> Vec<u8> {
        self.hash_parts(&[data])
    }
    fn hash_parts(self, parts: &[&[u8]]) -> Vec<u8> {
        match self {
            Self::Sha256 => {
                let mut h = Sha256::new();
                for p in parts {
                    h.update(p);
                }
                h.finalize().to_vec()
            }
            Self::Sha384 => {
                let mut h = Sha384::new();
                for p in parts {
                    h.update(p);
                }
                h.finalize().to_vec()
            }
            Self::Sha512 => {
                let mut h = Sha512::new();
                for p in parts {
                    h.update(p);
                }
                h.finalize().to_vec()
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct CertChainNode {
    pub subject: String,
    pub issuer: String,
    pub serial_number_hex: String,
    pub not_before_unix: i64,
    pub not_after_unix: i64,
    pub valid_at_reference_time: bool,
    pub is_ca: bool,
    /// Verification of THIS certificate's TBS signature by its issuer key:
    /// `Some(true/false)` when issuer (or self for root) is checked, `None` when external issuer is not in package.
    pub signature_verified_by_issuer: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct SignerVerification {
    pub status: CheckStatus,
    pub subject: String,
    pub serial_number_hex: String,
    pub key_type: String,
    pub digest_algorithm: String,
    pub signature_oid: String,
    pub signature_valid: bool,
    pub message_digest_matched: Option<bool>,
    pub content_type_matched: Option<bool>,
    pub detail: Option<String>,
    pub chain: Vec<CertChainNode>,
    pub chain_links_valid: bool,
    pub chain_valid_at_reference_time: bool,
    pub chain_ends_at_self_signed_root: bool,
    pub top_issuer: String,
    pub top_fingerprint_sha256: String,
    pub root_trust: String,
    pub signing_time_unix: Option<i64>,
    pub reference_time_unix: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct CmsVerification {
    pub status: CheckStatus,
    pub signer_count: usize,
    pub signers: Vec<SignerVerification>,
    pub detail: Option<String>,
    #[serde(skip)]
    pub first_signer_cert_der: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct PackageIntegrity {
    pub status: CheckStatus,
    pub digest_algorithm: String,
    pub expected_digest_hex: String,
    pub computed_digest_hex: Option<String>,
    pub chunk_count: usize,
    pub digest_format: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ProfileFields {
    pub profile_type: String,
    pub distribution_type: Option<String>,
    pub bundle_name: Option<String>,
    /// Profile JSON `version-code` is the Profile schema version (1 or 2), NOT app versionCode.
    pub profile_spec_version: Option<i64>,
    pub version_name: Option<String>,
    pub apl: Option<String>,
    pub not_before_unix: Option<i64>,
    pub not_after_unix: Option<i64>,
    pub valid_at_reference_time: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ProfileConsistency {
    pub bundle_name_matches_hap: Option<bool>,
    pub wildcard_bundle_name: bool,
    pub certificate_matches_signer: Option<bool>,
    pub public_key_matches_signer: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ProfileVerification {
    pub status: CheckStatus,
    pub encoding: String,
    pub cms_signature: Option<CmsVerification>,
    pub fields: Option<ProfileFields>,
    pub consistency: Option<ProfileConsistency>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct HapVerification {
    pub status: CheckStatus,
    pub checked_at_unix: i64,
    pub package_integrity: Option<PackageIntegrity>,
    pub hap_signature: Option<CmsVerification>,
    pub profile: Option<ProfileVerification>,
    pub summary_text: String,
    pub trust_scope_notes: Vec<String>,
}

/// Verify a HAP's signature block, package integrity, certificate chain and Profile.
/// `now_unix` is supplied by the host/JS layer so WASM never touches `SystemTime`.
pub fn verify_hap(hap: &HapArchive, now_unix: i64) -> HapVerification {
    let notes: Vec<String> = TRUST_NOTES.iter().map(|s| (*s).to_owned()).collect();
    let sign = match hap.sign_blocks() {
        Ok(Some(sign)) => sign,
        Ok(None) => {
            return HapVerification {
                status: CheckStatus::Unsigned,
                checked_at_unix: now_unix,
                package_integrity: None,
                hap_signature: None,
                profile: None,
                summary_text: "HAP 不包含签名块（未签名）".into(),
                trust_scope_notes: notes,
            };
        }
        Err(error) => {
            return HapVerification {
                status: CheckStatus::Failed,
                checked_at_unix: now_unix,
                package_integrity: None,
                hap_signature: None,
                profile: None,
                summary_text: format!("签名块解析失败：{error}"),
                trust_scope_notes: notes,
            };
        }
    };
    let config = hap.config().ok().flatten();
    verify_with_blocks(hap, &sign, config.as_ref(), now_unix, notes)
}

fn verify_with_blocks(
    hap: &HapArchive,
    sign: &HapSignBlocks,
    config: Option<&HapConfig>,
    now_unix: i64,
    notes: Vec<String>,
) -> HapVerification {
    let source = hap.source();
    let Some(sig_block) = sign.signature_scheme_block() else {
        return HapVerification {
            status: CheckStatus::Unsigned,
            checked_at_unix: now_unix,
            package_integrity: None,
            hap_signature: None,
            profile: None,
            summary_text: "签名区存在但缺少签名方案子块（0x20000000）".into(),
            trust_scope_notes: notes,
        };
    };
    let sig_bytes = match sig_block.content(source) {
        Ok(b) => b,
        Err(error) => {
            return HapVerification {
                status: CheckStatus::Failed,
                checked_at_unix: now_unix,
                package_integrity: None,
                hap_signature: Some(CmsVerification {
                    status: CheckStatus::Failed,
                    signer_count: 0,
                    signers: Vec::new(),
                    detail: Some(format!("签名块读取失败：{error}")),
                    first_signer_cert_der: None,
                }),
                profile: None,
                summary_text: format!("签名块读取失败：{error}"),
                trust_scope_notes: notes,
            };
        }
    };
    let signed = match decode_signed_data(&sig_bytes) {
        Ok(sd) => sd,
        Err(error) => {
            return HapVerification {
                status: CheckStatus::Unsupported,
                checked_at_unix: now_unix,
                package_integrity: None,
                hap_signature: Some(CmsVerification {
                    status: CheckStatus::Unsupported,
                    signer_count: 0,
                    signers: Vec::new(),
                    detail: Some(format!("CMS SignedData 解析失败：{error}")),
                    first_signer_cert_der: None,
                }),
                profile: verify_profile_block(source, sign, config, None, now_unix),
                summary_text: format!("HAP 签名块不是可识别的 CMS SignedData：{error}"),
                trust_scope_notes: notes,
            };
        }
    };

    let hap_signature = verify_cms(&signed, now_unix);
    let leaf_der = hap_signature.first_signer_cert_der.clone();
    let integrity = verify_package_integrity(hap, sign, &signed);
    let profile = verify_profile_block(source, sign, config, leaf_der.as_deref(), now_unix);

    let sig_ok = hap_signature.status == CheckStatus::Verified;
    let integ_ok = integrity.status == CheckStatus::Verified;
    let profile_ok = profile
        .as_ref()
        .map(|p| {
            p.status == CheckStatus::Verified
                || p.status == CheckStatus::NotApplicable
                || (p.status == CheckStatus::Unsigned
                    && p.consistency.as_ref().is_some_and(|c| {
                        c.bundle_name_matches_hap != Some(false)
                            && c.certificate_matches_signer != Some(false)
                    }))
        })
        .unwrap_or(true);
    let any_hard_fail = integrity.status == CheckStatus::Failed
        || hap_signature.status == CheckStatus::Failed
        || profile
            .as_ref()
            .is_some_and(|p| p.status == CheckStatus::Failed);
    let any_unsupported = integrity.status == CheckStatus::Unsupported
        || hap_signature.status == CheckStatus::Unsupported
        || profile
            .as_ref()
            .is_some_and(|p| p.status == CheckStatus::Unsupported);

    let (status, summary_text) = if any_hard_fail {
        let mut reasons = Vec::new();
        if integrity.status == CheckStatus::Failed {
            reasons.push("HAP 分块完整性摘要不匹配".to_owned());
        }
        if hap_signature.status == CheckStatus::Failed {
            reasons.push("HAP CMS 签名/证书链校验未通过".to_owned());
        }
        if let Some(p) = &profile
            && p.status == CheckStatus::Failed
        {
            reasons.push(
                p.detail
                    .clone()
                    .unwrap_or_else(|| "Profile 验签或一致性检查未通过".to_owned()),
            );
        }
        (
            CheckStatus::Failed,
            format!("验签失败：{}", reasons.join("；")),
        )
    } else if sig_ok && integ_ok && profile_ok {
        let unsigned_profile = profile
            .as_ref()
            .is_some_and(|p| p.status == CheckStatus::Unsigned);
        if unsigned_profile {
            (
                CheckStatus::Partial,
                "HAP 包完整性、CMS 签名与证书链校验通过；Profile 为明文格式（无 CMS 签名），一致性检查已通过".to_owned(),
            )
        } else {
            (
                CheckStatus::Verified,
                "HAP 包完整性、CMS 签名、证书链签名/有效期以及 Profile 验签与一致性均通过（根证书系统信任与吊销状态见说明）".to_owned(),
            )
        }
    } else if any_unsupported {
        (
            CheckStatus::Unsupported,
            "部分签名或摘要算法/编码超出当前离线验签支持范围，未能给出完整结论".to_owned(),
        )
    } else {
        (
            CheckStatus::Partial,
            "部分校验项未完成或结论不完整，详见各分项状态与详情".to_owned(),
        )
    };

    HapVerification {
        status,
        checked_at_unix: now_unix,
        package_integrity: Some(integrity),
        hap_signature: Some(hap_signature),
        profile,
        summary_text,
        trust_scope_notes: notes,
    }
}

fn decode_signed_data(bytes: &[u8]) -> Result<SignedData, String> {
    if let Ok(info) = ContentInfo::from_der(bytes)
        && let Ok(sd) = info.content.decode_as::<SignedData>()
    {
        return Ok(sd);
    }
    let normalized = super::ber::normalize(bytes).map_err(|e| format!("BER 规范化失败: {e}"))?;
    let info = ContentInfo::from_der(&normalized).map_err(|e| format!("ContentInfo: {e}"))?;
    info.content
        .decode_as::<SignedData>()
        .map_err(|e| format!("SignedData: {e}"))
}

fn all_x509_certs(sd: &SignedData) -> Vec<&Certificate> {
    let mut out = Vec::new();
    if let Some(set) = &sd.certificates {
        for choice in set.0.iter() {
            if let CertificateChoices::Certificate(cert) = choice {
                out.push(cert);
            }
        }
    }
    out
}

fn octet_bytes_from_any(any: &der::Any) -> Option<Vec<u8>> {
    any.decode_as::<OctetString>()
        .ok()
        .map(|o| o.as_bytes().to_vec())
}

fn find_attr_value<'a>(attrs: &'a Attributes, oid: &str) -> Option<&'a der::Any> {
    for attr in attrs.iter() {
        if attr.oid.to_string() == oid {
            return attr.values.iter().next();
        }
    }
    None
}

fn time_from_any(value: &der::Any) -> Option<i64> {
    let bytes = value.to_der().ok()?;
    let (tag, _, _) = read_tlv(&bytes)?;
    match tag {
        0x17 => der::asn1::UtcTime::from_der(&bytes)
            .ok()
            .map(|t| t.to_unix_duration().as_secs() as i64),
        0x18 => der::asn1::GeneralizedTime::from_der(&bytes)
            .ok()
            .map(|t| t.to_unix_duration().as_secs() as i64),
        _ => None,
    }
}

fn serial_hex<P: x509_cert::certificate::Profile>(
    serial: &x509_cert::serial_number::SerialNumber<P>,
) -> String {
    let der = serial.to_der().unwrap_or_default();
    if let Some((0x02, val, _)) = read_tlv(&der) {
        return to_hex(strip_int_zeros(val));
    }
    to_hex(&der)
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn verify_cms(sd: &SignedData, now_unix: i64) -> CmsVerification {
    let certs = all_x509_certs(sd);
    let econtent = econtent_octets(sd);
    let signer_count = sd.signer_infos.0.iter().count();

    if signer_count == 0 {
        return CmsVerification {
            status: CheckStatus::Unsupported,
            signer_count: 0,
            signers: Vec::new(),
            detail: Some("SignedData 中没有 SignerInfo".into()),
            first_signer_cert_der: None,
        };
    }

    let mut results = Vec::new();
    let mut first_leaf_der = None;
    for si in sd.signer_infos.0.iter() {
        let matched_idx = match_signer_cert(&si.sid, &certs);
        let digest_name = HashAlg::from_oid(&si.digest_alg.oid)
            .map(|h| h.name())
            .unwrap_or("unknown");
        let Some(idx) = matched_idx else {
            results.push(SignerVerification {
                status: CheckStatus::Failed,
                subject: "<未找到对应证书>".into(),
                serial_number_hex: String::new(),
                key_type: "unknown".into(),
                digest_algorithm: digest_name.into(),
                signature_oid: si.signature_algorithm.oid.to_string(),
                signature_valid: false,
                message_digest_matched: None,
                content_type_matched: None,
                detail: Some("SignerInfo.sid 未匹配 CMS 内嵌的任何 X.509 证书".into()),
                chain: Vec::new(),
                chain_links_valid: false,
                chain_valid_at_reference_time: false,
                chain_ends_at_self_signed_root: false,
                top_issuer: String::new(),
                top_fingerprint_sha256: String::new(),
                root_trust: "unknown".into(),
                signing_time_unix: None,
                reference_time_unix: now_unix,
            });
            continue;
        };
        let cert = certs[idx];
        let cert_der = cert.to_der().unwrap_or_default();
        if first_leaf_der.is_none() {
            first_leaf_der = Some(cert_der);
        }

        let mut detail: Option<String> = None;
        let (message_digest_matched, content_type_matched, signed_input) = match &si.signed_attrs {
            Some(attrs) if !attrs.is_empty() => {
                let md_matched = find_attr_value(attrs, ATTR_MESSAGE_DIGEST_OID)
                    .and_then(octet_bytes_from_any)
                    .and_then(|digest| {
                        HashAlg::from_oid(&si.digest_alg.oid).map(|h| h.hash(&econtent) == digest)
                    })
                    .unwrap_or(false);
                let ct_matched = find_attr_value(attrs, ATTR_CONTENT_TYPE_OID)
                    .and_then(|v| v.decode_as::<ObjectIdentifier>().ok())
                    .map(|oid| oid == sd.encap_content_info.econtent_type);
                if !md_matched {
                    detail = Some("CMS messageDigest 签名属性与内容摘要不一致".into());
                }
                (
                    Some(md_matched),
                    ct_matched,
                    attrs.to_der().unwrap_or_default(),
                )
            }
            _ => (None, None, econtent.clone()),
        };

        let (sig_valid, key_type, outcome_detail) = verify_signature_input(
            &cert.tbs_certificate.subject_public_key_info,
            &si.signature_algorithm,
            &si.digest_alg,
            &signed_input,
            si.signature.as_bytes(),
        );
        if detail.is_none() {
            detail = outcome_detail;
        }

        let signing_time_unix = si
            .signed_attrs
            .as_ref()
            .and_then(|attrs| find_attr_value(attrs, ATTR_SIGNING_TIME_OID))
            .and_then(time_from_any);
        let reference_time = signing_time_unix.unwrap_or(now_unix);
        let chain_info = build_chain(idx, &certs, reference_time);

        let verified = sig_valid
            && message_digest_matched.unwrap_or(true)
            && content_type_matched.unwrap_or(true)
            && chain_info.links_valid
            && chain_info.valid_at_reference_time;
        let status = if verified {
            CheckStatus::Verified
        } else if key_type == "unsupported" {
            CheckStatus::Unsupported
        } else {
            CheckStatus::Failed
        };
        results.push(SignerVerification {
            status,
            subject: cert.tbs_certificate.subject.to_string(),
            serial_number_hex: serial_hex(&cert.tbs_certificate.serial_number),
            key_type,
            digest_algorithm: digest_name.into(),
            signature_oid: si.signature_algorithm.oid.to_string(),
            signature_valid: sig_valid,
            message_digest_matched,
            content_type_matched,
            detail,
            chain: chain_info.nodes,
            chain_links_valid: chain_info.links_valid,
            chain_valid_at_reference_time: chain_info.valid_at_reference_time,
            chain_ends_at_self_signed_root: chain_info.ends_self_signed_root,
            top_issuer: chain_info.top_issuer,
            top_fingerprint_sha256: chain_info.top_fingerprint_sha256,
            root_trust: chain_info.root_trust,
            signing_time_unix,
            reference_time_unix: reference_time,
        });
    }

    let overall = if results.iter().all(|s| s.status == CheckStatus::Verified) {
        CheckStatus::Verified
    } else if results.iter().any(|s| s.status == CheckStatus::Failed) {
        CheckStatus::Failed
    } else {
        CheckStatus::Unsupported
    };
    CmsVerification {
        status: overall,
        signer_count: results.len(),
        signers: results,
        detail: None,
        first_signer_cert_der: first_leaf_der,
    }
}

fn read_tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    if input.len() < 2 {
        return None;
    }
    let tag = input[0];
    let lb = input[1];
    let (len, header_len) = if lb & 0x80 == 0 {
        (lb as usize, 2usize)
    } else {
        let count = (lb & 0x7f) as usize;
        if count == 0 || count > 4 || input.len() < 2 + count {
            return None;
        }
        let mut n = 0usize;
        for &b in &input[2..2 + count] {
            n = (n << 8) | b as usize;
        }
        (n, 2 + count)
    };
    let total = header_len.checked_add(len)?;
    if total > input.len() {
        return None;
    }
    Some((tag, &input[header_len..total], &input[total..]))
}

fn wrap_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len() + 6);
    out.push(tag);
    let len = value.len();
    if len < 128 {
        out.push(len as u8);
    } else {
        let mut tmp = Vec::new();
        let mut n = len;
        while n > 0 {
            tmp.push((n & 0xff) as u8);
            n >>= 8;
        }
        tmp.reverse();
        out.push(0x80 | tmp.len() as u8);
        out.extend_from_slice(&tmp);
    }
    out.extend_from_slice(value);
    out
}

fn oid_from_tlv(tlv_bytes: &[u8]) -> Option<ObjectIdentifier> {
    ObjectIdentifier::from_der(tlv_bytes).ok()
}

fn oid_from_context_inner(inner: &[u8]) -> Option<ObjectIdentifier> {
    if let Some((tag, val, _)) = read_tlv(inner) {
        if tag == 0x06 {
            return oid_from_tlv(&wrap_tlv(0x06, val));
        }
        if tag == 0x30
            && let Some((t2, v2, _)) = read_tlv(val)
            && t2 == 0x06
        {
            return oid_from_tlv(&wrap_tlv(0x06, v2));
        }
    }
    None
}

struct RsaPub {
    n: BigUint,
    e: BigUint,
    k: usize,
}

fn parse_rsa_pubkey(key_der: &[u8]) -> Option<RsaPub> {
    let (tag, seq, _) = read_tlv(key_der)?;
    if tag != 0x30 {
        return None;
    }
    let (t1, mod_raw, rest) = read_tlv(seq)?;
    if t1 != 0x02 {
        return None;
    }
    let (t2, exp_raw, _) = read_tlv(rest)?;
    if t2 != 0x02 {
        return None;
    }
    let mod_clean = strip_int_zeros(mod_raw);
    let exp_clean = strip_int_zeros(exp_raw);
    let k = mod_clean.len();
    if k == 0 {
        return None;
    }
    Some(RsaPub {
        n: BigUint::from_bytes_be(mod_clean),
        e: BigUint::from_bytes_be(exp_clean),
        k,
    })
}

fn strip_int_zeros(mut b: &[u8]) -> &[u8] {
    while b.len() > 1 && b[0] == 0 {
        b = &b[1..];
    }
    b
}

fn rsa_modexp_bytes(key: &RsaPub, sig: &[u8]) -> Option<Vec<u8>> {
    if sig.len() != key.k {
        return None;
    }
    let s = BigUint::from_bytes_be(sig);
    if s >= key.n {
        return None;
    }
    let m = s.modpow(&key.e, &key.n);
    let bytes = m.to_bytes_be();
    if bytes.len() > key.k {
        return None;
    }
    let mut out = vec![0u8; key.k - bytes.len()];
    out.extend_from_slice(&bytes);
    Some(out)
}

fn emsa_pkcs1_v15(hash: HashAlg, msg_hash: &[u8], em_len: usize) -> Option<Vec<u8>> {
    let prefix: &[u8] = match hash {
        HashAlg::Sha256 => &[
            0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x01, 0x05, 0x00, 0x04, 0x20,
        ],
        HashAlg::Sha384 => &[
            0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x02, 0x05, 0x00, 0x04, 0x30,
        ],
        HashAlg::Sha512 => &[
            0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x03, 0x05, 0x00, 0x04, 0x40,
        ],
    };
    let t_len = prefix.len() + msg_hash.len();
    if em_len < t_len + 11 {
        return None;
    }
    let ps_len = em_len - t_len - 3;
    if ps_len < 8 {
        return None;
    }
    let mut em = Vec::with_capacity(em_len);
    em.extend_from_slice(&[0x00, 0x01]);
    em.resize(2 + ps_len, 0xff);
    em.push(0x00);
    em.extend_from_slice(prefix);
    em.extend_from_slice(msg_hash);
    Some(em)
}

struct PssParams {
    hash: HashAlg,
    mgf_hash: HashAlg,
    salt_len: Option<usize>,
    trailer: u8,
}

fn parse_pss_params(
    params: Option<&der::Any>,
    fallback_hash: HashAlg,
) -> Result<PssParams, String> {
    let mut p = PssParams {
        hash: fallback_hash,
        mgf_hash: fallback_hash,
        salt_len: None,
        trailer: 0xbc,
    };
    let Some(any) = params else {
        return Ok(p);
    };
    if any.is_null() {
        return Ok(p);
    }
    let outer_der = any
        .to_der()
        .map_err(|e| format!("PSS parameters 编码失败: {e}"))?;
    let Some((0x30, body, _)) = read_tlv(&outer_der) else {
        return Err("PSS parameters 不是 SEQUENCE".into());
    };
    let mut rest = body;
    while !rest.is_empty() {
        let Some((tag, val, next)) = read_tlv(rest) else {
            return Err("PSS parameters TLV 解析失败".into());
        };
        rest = next;
        match tag {
            0xa0 => {
                if let Some(oid) = oid_from_context_inner(val) {
                    p.hash = HashAlg::from_oid(&oid)
                        .ok_or_else(|| format!("PSS hash OID {oid} 暂不支持"))?;
                }
            }
            0xa1 => {
                let body = if val.first() == Some(&0x30) {
                    read_tlv(val).map(|(_, b, _)| b).unwrap_or(val)
                } else {
                    val
                };
                if let Some((t, oid_v, tail)) = read_tlv(body)
                    && t == 0x06
                {
                    if let Some(mgf_oid) = oid_from_tlv(&wrap_tlv(0x06, oid_v))
                        && mgf_oid.to_string() != "1.2.840.113549.1.1.8"
                    {
                        return Err(format!("不支持的掩码生成函数 OID {mgf_oid}"));
                    }
                    if !tail.is_empty()
                        && let Some(h_oid) = oid_from_context_inner(tail)
                    {
                        p.mgf_hash = HashAlg::from_oid(&h_oid)
                            .ok_or_else(|| format!("MGF1 hash OID {h_oid} 暂不支持"))?;
                    }
                }
            }
            0x82 | 0xa2 => {
                let int_bytes = if tag == 0x82 {
                    val
                } else {
                    read_tlv(val)
                        .filter(|(t, _, _)| *t == 0x02)
                        .map(|(_, v, _)| v)
                        .ok_or("saltLength 内层不是 INTEGER")?
                };
                let mut n: u64 = 0;
                for &b in strip_int_zeros(int_bytes) {
                    n = (n << 8) | b as u64;
                }
                p.salt_len = Some(n as usize);
            }
            0x83 | 0xa3 => {
                let int_bytes = if tag == 0x83 {
                    val
                } else {
                    read_tlv(val)
                        .filter(|(t, _, _)| *t == 0x02)
                        .map(|(_, v, _)| v)
                        .unwrap_or(&[1])
                };
                let b = *strip_int_zeros(int_bytes).last().unwrap_or(&1);
                p.trailer = if b == 1 { 0xbc } else { b };
            }
            _ => {}
        }
    }
    Ok(p)
}

fn mgf1_xor(mgf_hash: HashAlg, seed: &[u8], out_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(out_len);
    let mut counter: u32 = 0;
    while out.len() < out_len {
        let c = counter.to_be_bytes();
        out.extend_from_slice(&mgf_hash.hash_parts(&[seed, &c]));
        counter += 1;
    }
    out.truncate(out_len);
    out
}

fn verify_rsa_pss(msg_hash: &[u8], em_full: &[u8], modulus_bits: usize, p: &PssParams) -> bool {
    let h_len = p.hash.output_len();
    let em_bits = modulus_bits.saturating_sub(1);
    let em_len = em_bits.div_ceil(8);
    if em_bits == 0 || em_full.len() < em_len {
        return false;
    }
    let em = &em_full[em_full.len() - em_len..];
    let keep_mask: u8 = if em_len * 8 > em_bits {
        0xFFu8 >> (em_len * 8 - em_bits)
    } else {
        0xFF
    };
    if em[em.len() - 1] != p.trailer || (em[0] & !keep_mask) != 0 {
        return false;
    }
    let Some(db_len) = em_len.checked_sub(h_len + 1) else {
        return false;
    };
    let masked_db = &em[..db_len];
    let h = &em[db_len..db_len + h_len];
    let mask = mgf1_xor(p.mgf_hash, h, db_len);
    let mut db: Vec<u8> = masked_db
        .iter()
        .zip(mask.iter())
        .map(|(a, b)| a ^ b)
        .collect();
    db[0] &= keep_mask;

    let salt = if let Some(s_len) = p.salt_len {
        if db_len < s_len + h_len + 2 {
            return false;
        }
        let ps_len = db_len - s_len - 1;
        if !db[..ps_len].iter().all(|&b| b == 0) || db[ps_len] != 0x01 {
            return false;
        }
        &db[ps_len + 1..]
    } else {
        let mut idx = 0;
        while idx < db.len() && db[idx] == 0 {
            idx += 1;
        }
        if idx >= db.len() || db[idx] != 0x01 {
            return false;
        }
        &db[idx + 1..]
    };

    let eight_zeros = [0u8; 8];
    let h2 = p.hash.hash_parts(&[&eight_zeros, msg_hash, salt]);
    h2 == h
}

enum SigOutcome {
    Valid,
    Invalid(String),
    Unsupported(String),
}

fn verify_signature_input(
    spki: &SubjectPublicKeyInfoOwned,
    sig_alg: &AlgorithmIdentifierOwned,
    digest_alg: &AlgorithmIdentifierOwned,
    signed_bytes: &[u8],
    sig: &[u8],
) -> (bool, String, Option<String>) {
    match verify_signature_inner(spki, sig_alg, digest_alg, signed_bytes, sig) {
        SigOutcome::Valid => (true, key_kind_name(spki), None),
        SigOutcome::Invalid(msg) => (false, key_kind_name(spki), Some(msg)),
        SigOutcome::Unsupported(msg) => (false, "unsupported".into(), Some(msg)),
    }
}

fn key_kind_name(spki: &SubjectPublicKeyInfoOwned) -> String {
    let oid = spki.algorithm.oid.to_string();
    if oid == OID_RSA_ENCRYPTION {
        "RSA".into()
    } else if oid == OID_EC_PUBLIC_KEY {
        "ECDSA".into()
    } else {
        "unsupported".into()
    }
}

fn spki_curve_oid_str(spki: &SubjectPublicKeyInfoOwned) -> Option<String> {
    let p = spki.algorithm.parameters.as_ref()?;
    let der_bytes = p.to_der().ok()?;
    oid_from_tlv(&der_bytes).map(|o| o.to_string())
}

fn verify_signature_inner(
    spki: &SubjectPublicKeyInfoOwned,
    sig_alg: &AlgorithmIdentifierOwned,
    digest_alg: &AlgorithmIdentifierOwned,
    signed_bytes: &[u8],
    sig: &[u8],
) -> SigOutcome {
    let key_oid = spki.algorithm.oid.to_string();
    if key_oid == OID_RSA_ENCRYPTION {
        let Some(key) = parse_rsa_pubkey(spki.subject_public_key.raw_bytes()) else {
            return SigOutcome::Invalid("RSA SPKI 公钥解析失败".into());
        };
        let sig_oid = sig_alg.oid.to_string();
        if sig_oid == OID_RSA_PSS {
            let fallback = HashAlg::from_oid(&digest_alg.oid).unwrap_or(HashAlg::Sha256);
            let p = match parse_pss_params(sig_alg.parameters.as_ref(), fallback) {
                Ok(p) => p,
                Err(e) => return SigOutcome::Unsupported(e),
            };
            let Some(em) = rsa_modexp_bytes(&key, sig) else {
                return SigOutcome::Invalid("RSA 模幂结果长度或范围异常".into());
            };
            let mh = p.hash.hash(signed_bytes);
            return if verify_rsa_pss(&mh, &em, key.n.bits() as usize, &p) {
                SigOutcome::Valid
            } else {
                SigOutcome::Invalid("RSA-PSS 签名或填充校验未通过".into())
            };
        }
        let hash = HashAlg::from_oid(&digest_alg.oid).or(match sig_oid.as_str() {
            "1.2.840.113549.1.1.11" => Some(HashAlg::Sha256),
            "1.2.840.113549.1.1.12" => Some(HashAlg::Sha384),
            "1.2.840.113549.1.1.13" => Some(HashAlg::Sha512),
            _ => None,
        });
        let Some(hash) = hash else {
            return SigOutcome::Unsupported(format!("不支持的 RSA 摘要算法 OID {sig_oid}"));
        };
        let Some(em) = rsa_modexp_bytes(&key, sig) else {
            return SigOutcome::Invalid("RSA 模幂结果长度或范围异常".into());
        };
        let mh = hash.hash(signed_bytes);
        let Some(expected) = emsa_pkcs1_v15(hash, &mh, key.k) else {
            return SigOutcome::Invalid("RSA 密钥长度不足以容纳摘要".into());
        };
        return if em == expected {
            SigOutcome::Valid
        } else {
            SigOutcome::Invalid("RSA PKCS#1 v1.5 签名验证未通过".into())
        };
    }

    if key_oid == OID_EC_PUBLIC_KEY {
        let point = spki.subject_public_key.raw_bytes();
        let curve_oid = spki_curve_oid_str(spki);
        let is_p256 = curve_oid.as_deref() == Some(OID_CURVE_P256)
            || (curve_oid.is_none() && point.len() == 65);
        let is_p384 = curve_oid.as_deref() == Some(OID_CURVE_P384)
            || (curve_oid.is_none() && point.len() == 97);
        let sig_oid = sig_alg.oid.to_string();
        let hash = match sig_oid.as_str() {
            OID_ECDSA_SHA256 => HashAlg::Sha256,
            OID_ECDSA_SHA384 => HashAlg::Sha384,
            OID_ECDSA_SHA512 => HashAlg::Sha512,
            _ => HashAlg::from_oid(&digest_alg.oid).unwrap_or(HashAlg::Sha256),
        };
        let prehash = hash.hash(signed_bytes);
        if is_p256 {
            let Ok(vk) = p256::ecdsa::VerifyingKey::from_sec1_bytes(point) else {
                return SigOutcome::Invalid("P-256 公钥解析失败".into());
            };
            let sig_parsed =
                P256Signature::from_der(sig).or_else(|_| P256Signature::from_slice(sig));
            return match sig_parsed {
                Ok(s) => {
                    if PrehashVerifier::verify_prehash(&vk, &prehash, &s).is_ok() {
                        SigOutcome::Valid
                    } else {
                        SigOutcome::Invalid("ECDSA P-256 签名验证未通过".into())
                    }
                }
                Err(_) => SigOutcome::Invalid("ECDSA 签名编码不是合法的 DER 序列".into()),
            };
        }
        if is_p384 {
            let Ok(vk) = p384::ecdsa::VerifyingKey::from_sec1_bytes(point) else {
                return SigOutcome::Invalid("P-384 公钥解析失败".into());
            };
            let sig_parsed =
                P384Signature::from_der(sig).or_else(|_| P384Signature::from_slice(sig));
            return match sig_parsed {
                Ok(s) => {
                    if PrehashVerifier::verify_prehash(&vk, &prehash, &s).is_ok() {
                        SigOutcome::Valid
                    } else {
                        SigOutcome::Invalid("ECDSA P-384 签名验证未通过".into())
                    }
                }
                Err(_) => SigOutcome::Invalid("ECDSA 签名编码不是合法的 DER 序列".into()),
            };
        }
        return SigOutcome::Unsupported("仅支持 P-256 / P-384 椭圆曲线".into());
    }
    SigOutcome::Unsupported(format!("不支持的公钥类型 OID {key_oid}"))
}

fn hash_for_cert_sig(cert: &Certificate) -> HashAlg {
    let oid_s = cert.signature_algorithm.oid.to_string();
    HashAlg::from_oid(&cert.signature_algorithm.oid)
        .or(match oid_s.as_str() {
            "1.2.840.113549.1.1.11" => Some(HashAlg::Sha256),
            "1.2.840.113549.1.1.12" => Some(HashAlg::Sha384),
            "1.2.840.113549.1.1.13" => Some(HashAlg::Sha512),
            _ => None,
        })
        .unwrap_or(HashAlg::Sha256)
}

fn verify_cert_signed_by(cert: &Certificate, issuer: &Certificate) -> bool {
    let Ok(tbs_der) = cert.tbs_certificate.to_der() else {
        return false;
    };
    let sig_bytes = cert.signature.raw_bytes();
    let sig_oid = cert.signature_algorithm.oid.to_string();
    let hash = hash_for_cert_sig(cert);
    let issuer_spki = &issuer.tbs_certificate.subject_public_key_info;
    let key_oid = issuer_spki.algorithm.oid.to_string();

    if key_oid == OID_RSA_ENCRYPTION {
        let Some(key) = parse_rsa_pubkey(issuer_spki.subject_public_key.raw_bytes()) else {
            return false;
        };
        let Some(em) = rsa_modexp_bytes(&key, sig_bytes) else {
            return false;
        };
        if sig_oid == OID_RSA_PSS {
            let Ok(p) = parse_pss_params(cert.signature_algorithm.parameters.as_ref(), hash) else {
                return false;
            };
            let mh = p.hash.hash(&tbs_der);
            return verify_rsa_pss(&mh, &em, key.n.bits() as usize, &p);
        }
        let mh = hash.hash(&tbs_der);
        return emsa_pkcs1_v15(hash, &mh, key.k)
            .map(|expected| em == expected)
            .unwrap_or(false);
    }
    if key_oid == OID_EC_PUBLIC_KEY {
        let point = issuer_spki.subject_public_key.raw_bytes();
        let curve_oid = spki_curve_oid_str(issuer_spki);
        let is_p256 = curve_oid.as_deref() == Some(OID_CURVE_P256)
            || (curve_oid.is_none() && point.len() == 65);
        let is_p384 = curve_oid.as_deref() == Some(OID_CURVE_P384)
            || (curve_oid.is_none() && point.len() == 97);
        let prehash = hash.hash(&tbs_der);
        if is_p256
            && let Ok(vk) = p256::ecdsa::VerifyingKey::from_sec1_bytes(point)
            && let Ok(s) =
                P256Signature::from_der(sig_bytes).or_else(|_| P256Signature::from_slice(sig_bytes))
        {
            return PrehashVerifier::verify_prehash(&vk, &prehash, &s).is_ok();
        }
        if is_p384
            && let Ok(vk) = p384::ecdsa::VerifyingKey::from_sec1_bytes(point)
            && let Ok(s) =
                P384Signature::from_der(sig_bytes).or_else(|_| P384Signature::from_slice(sig_bytes))
        {
            return PrehashVerifier::verify_prehash(&vk, &prehash, &s).is_ok();
        }
    }
    false
}

fn cert_is_ca(cert: &Certificate) -> bool {
    if let Some(exts) = &cert.tbs_certificate.extensions {
        for ext in exts.iter() {
            if ext.extn_id.to_string() == OID_EXT_BASIC_CONSTRAINTS
                && let Some((0x30, seq, _)) = read_tlv(ext.extn_value.as_bytes())
                && let Some((0x01, val, _)) = read_tlv(seq)
            {
                return val.first().copied().unwrap_or(0) != 0;
            }
        }
    }
    false
}

struct ChainInfo {
    nodes: Vec<CertChainNode>,
    links_valid: bool,
    valid_at_reference_time: bool,
    ends_self_signed_root: bool,
    top_issuer: String,
    top_fingerprint_sha256: String,
    root_trust: String,
}

fn build_chain(leaf_idx: usize, certs: &[&Certificate], reference_time: i64) -> ChainInfo {
    let mut indices = vec![leaf_idx];
    let mut hard_broken_link = false;
    let mut per_cert_issuer_ok: Vec<Option<bool>> = vec![None];

    for _ in 0..8 {
        let cur_idx = *indices.last().unwrap();
        let cur = certs[cur_idx];
        let issuer_dn = cur.tbs_certificate.issuer.to_der().unwrap_or_default();
        let subj_dn = cur.tbs_certificate.subject.to_der().unwrap_or_default();

        if issuer_dn == subj_dn {
            let self_ok = verify_cert_signed_by(cur, cur);
            *per_cert_issuer_ok.last_mut().unwrap() = Some(self_ok);
            if !self_ok {
                hard_broken_link = true;
            }
            break;
        }

        let mut found_valid: Option<usize> = None;
        let mut found_any: Option<usize> = None;
        for (j, cand) in certs.iter().enumerate() {
            if indices.contains(&j) {
                continue;
            }
            if cand.tbs_certificate.subject.to_der().unwrap_or_default() != issuer_dn {
                continue;
            }
            found_any = Some(j);
            if verify_cert_signed_by(cur, cand) {
                found_valid = Some(j);
                break;
            }
        }

        if let Some(j) = found_valid {
            *per_cert_issuer_ok.last_mut().unwrap() = Some(true);
            indices.push(j);
            per_cert_issuer_ok.push(None);
            continue;
        }
        if let Some(j) = found_any {
            *per_cert_issuer_ok.last_mut().unwrap() = Some(false);
            hard_broken_link = true;
            indices.push(j);
            per_cert_issuer_ok.push(None);
        } else {
            *per_cert_issuer_ok.last_mut().unwrap() = None;
        }
        break;
    }

    let mut nodes = Vec::new();
    for (i, &idx) in indices.iter().enumerate() {
        let c = certs[idx];
        let nb = c
            .tbs_certificate
            .validity
            .not_before
            .to_unix_duration()
            .as_secs() as i64;
        let na = c
            .tbs_certificate
            .validity
            .not_after
            .to_unix_duration()
            .as_secs() as i64;
        nodes.push(CertChainNode {
            subject: c.tbs_certificate.subject.to_string(),
            issuer: c.tbs_certificate.issuer.to_string(),
            serial_number_hex: serial_hex(&c.tbs_certificate.serial_number),
            not_before_unix: nb,
            not_after_unix: na,
            valid_at_reference_time: nb <= reference_time && reference_time <= na,
            is_ca: cert_is_ca(c),
            signature_verified_by_issuer: per_cert_issuer_ok[i],
        });
    }

    let links_valid = !hard_broken_link
        && nodes
            .iter()
            .all(|n| n.signature_verified_by_issuer != Some(false));
    let valid_at_ref = nodes.iter().all(|n| n.valid_at_reference_time);
    let last_node = nodes.last().unwrap();
    let ends_self_signed = last_node.subject == last_node.issuer
        && last_node.signature_verified_by_issuer == Some(true);
    let top_issuer = last_node.issuer.clone();
    let top_cert = certs[*indices.last().unwrap()];
    let top_fp = to_hex(&Sha256::digest(top_cert.to_der().unwrap_or_default()));

    let top_is_oh_root = last_node
        .subject
        .contains("CN=OpenHarmony Application Root CA")
        || last_node.issuer.contains("OpenHarmony Application Root CA");
    let root_trust = if ends_self_signed && top_is_oh_root {
        "self_signed_openharmony_root_subject"
    } else if ends_self_signed {
        "self_signed_local_root_unanchored"
    } else if top_is_oh_root {
        "issuer_is_openharmony_root_not_in_package"
    } else {
        "external_root_issuer_not_in_package"
    };

    ChainInfo {
        nodes,
        links_valid,
        valid_at_reference_time: valid_at_ref,
        ends_self_signed_root: ends_self_signed,
        top_issuer,
        top_fingerprint_sha256: top_fp,
        root_trust: root_trust.into(),
    }
}

fn match_signer_cert(sid: &SignerIdentifier, certs: &[&Certificate]) -> Option<usize> {
    match sid {
        SignerIdentifier::IssuerAndSerialNumber(is) => {
            let issuer_der = is.issuer.to_der().ok()?;
            let serial_der = is.serial_number.to_der().ok()?;
            certs.iter().position(|c| {
                c.tbs_certificate.issuer.to_der().ok().as_deref() == Some(issuer_der.as_slice())
                    && c.tbs_certificate.serial_number.to_der().ok().as_deref()
                        == Some(serial_der.as_slice())
            })
        }
        SignerIdentifier::SubjectKeyIdentifier(ski) => {
            let want = ski.0.as_bytes();
            certs.iter().position(|c| {
                if let Some(exts) = &c.tbs_certificate.extensions {
                    for ext in exts.iter() {
                        if ext.extn_id.to_string() == OID_EXT_SKI
                            && let Some((0x04, val, _)) = read_tlv(ext.extn_value.as_bytes())
                            && val == want
                        {
                            return true;
                        }
                    }
                }
                false
            })
        }
    }
}

fn econtent_octets(sd: &SignedData) -> Vec<u8> {
    sd.encap_content_info
        .econtent
        .as_ref()
        .and_then(octet_bytes_from_any)
        .unwrap_or_default()
}

fn verify_package_integrity(
    hap: &HapArchive,
    sign: &HapSignBlocks,
    sd: &SignedData,
) -> PackageIntegrity {
    match compute_package_digest(hap, sign, sd) {
        Ok((computed, expected, alg, format, chunks)) => {
            let matched = computed == expected;
            PackageIntegrity {
                status: if matched {
                    CheckStatus::Verified
                } else {
                    CheckStatus::Failed
                },
                digest_algorithm: alg.name().into(),
                expected_digest_hex: to_hex(&expected),
                computed_digest_hex: Some(to_hex(&computed)),
                chunk_count: chunks,
                digest_format: format,
                detail: if matched {
                    None
                } else {
                    Some("重算的 HAP 分块完整性摘要与 CMS econtent 中签名摘要不一致".into())
                },
            }
        }
        Err(error) => PackageIntegrity {
            status: CheckStatus::Unsupported,
            digest_algorithm: "unknown".into(),
            expected_digest_hex: String::new(),
            computed_digest_hex: None,
            chunk_count: 0,
            digest_format: "unknown".into(),
            detail: Some(error),
        },
    }
}

fn feed_source_chunks(
    source: &Source,
    mut pos: u64,
    mut remaining: u64,
    hash: HashAlg,
    hashes: &mut Vec<u8>,
    total_chunks: &mut u64,
) -> Result<(), String> {
    while remaining > 0 {
        let take = remaining.min(CHUNK_SIZE);
        let bytes = source
            .read(pos, take)
            .map_err(|e| format!("读取 HAP 摘要区间失败: {e}"))?;
        feed_one_chunk(&bytes, hash, hashes, total_chunks);
        pos += take;
        remaining -= take;
    }
    Ok(())
}

fn feed_one_chunk(bytes: &[u8], hash: HashAlg, hashes: &mut Vec<u8>, total_chunks: &mut u64) {
    let lb = (bytes.len() as u32).to_le_bytes();
    let prefix = [0xa5u8, lb[0], lb[1], lb[2], lb[3]];
    hashes.extend_from_slice(&hash.hash_parts(&[&prefix, bytes]));
    *total_chunks += 1;
}

type IntegrityDigestResult = (Vec<u8>, Vec<u8>, HashAlg, String, usize);

fn compute_package_digest(
    hap: &HapArchive,
    sign: &HapSignBlocks,
    sd: &SignedData,
) -> Result<IntegrityDigestResult, String> {
    let econtent = econtent_octets(sd);
    let (hash, expected, format) = parse_econtent_digest(&econtent, sd)?;
    let source = hap.source();
    let eocd = hap.eocd();

    let sign_offset = sign.range.offset;
    let cd_offset = eocd.central_directory.offset;
    let eocd_offset = eocd.range.offset;
    if sign_offset > source.len() || eocd_offset > source.len() || eocd_offset < cd_offset {
        return Err("签名块/中央目录/EOCD 偏移越界".into());
    }

    let mut hashes: Vec<u8> = Vec::new();
    let mut total_chunks: u64 = 0;
    feed_source_chunks(source, 0, sign_offset, hash, &mut hashes, &mut total_chunks)?;
    feed_source_chunks(
        source,
        cd_offset,
        eocd_offset - cd_offset,
        hash,
        &mut hashes,
        &mut total_chunks,
    )?;

    let mut eocd_bytes = source
        .read(eocd_offset, source.len() - eocd_offset)
        .map_err(|e| format!("读取 EOCD 失败: {e}"))?;
    if eocd_bytes.len() < 22 {
        return Err("EOCD 长度不足 22 字节".into());
    }
    if sign_offset > u32::MAX as u64 {
        return Err("签名块偏移超出 u32 范围".into());
    }
    eocd_bytes[16..20].copy_from_slice(&(sign_offset as u32).to_le_bytes());
    for part in eocd_bytes.chunks(CHUNK_SIZE as usize) {
        feed_one_chunk(part, hash, &mut hashes, &mut total_chunks);
    }

    let mut level_one = Vec::with_capacity(5 + hashes.len());
    level_one.push(0x5a);
    level_one.extend_from_slice(&(total_chunks as u32).to_le_bytes());
    level_one.extend_from_slice(&hashes);

    let mut opt_buffers: Vec<Vec<u8>> = Vec::new();
    for b in &sign.blocks {
        if matches!(
            b.block_type,
            PROOF_OF_ROTATION_BLOCK_ID | PROFILE_BLOCK_ID | PROPERTY_BLOCK_ID
        ) {
            opt_buffers.push(
                b.content(source)
                    .map_err(|e| format!("读取可选签名子块失败: {e}"))?,
            );
        }
    }
    let mut parts: Vec<&[u8]> = vec![&level_one];
    for b in &opt_buffers {
        parts.push(b);
    }
    let computed = hash.hash_parts(&parts);
    Ok((computed, expected, hash, format, total_chunks as usize))
}

fn parse_econtent_digest(
    econtent: &[u8],
    sd: &SignedData,
) -> Result<(HashAlg, Vec<u8>, String), String> {
    if econtent.len() >= 20 {
        let block_len = i32::from_le_bytes(econtent[8..12].try_into().unwrap());
        let alg_id = i32::from_le_bytes(econtent[12..16].try_into().unwrap());
        let digest_len = i32::from_le_bytes(econtent[16..20].try_into().unwrap());
        if block_len > 0
            && digest_len >= 0
            && block_len as i64 == digest_len as i64 + 8
            && 20 + (digest_len as usize) <= econtent.len()
        {
            let hash = HashAlg::from_hap_sign_alg_id(alg_id)
                .ok_or_else(|| format!("econtent 摘要块中的签名算法 ID 0x{alg_id:x} 暂不支持"))?;
            if digest_len as usize != hash.output_len() {
                return Err(format!(
                    "econtent 摘要长度 {} 与算法 {} 输出长度 {} 不一致",
                    digest_len,
                    hash.name(),
                    hash.output_len()
                ));
            }
            return Ok((
                hash,
                econtent[20..20 + digest_len as usize].to_vec(),
                "hap_digest_block".into(),
            ));
        }
    }
    if matches!(econtent.len(), 32 | 48 | 64)
        && let Some(hash) = HashAlg::from_oid(
            &sd.signer_infos
                .0
                .iter()
                .next()
                .map(|s| s.digest_alg.oid)
                .unwrap_or_else(|| ObjectIdentifier::new_unwrap(HASH_SHA256_OID)),
        )
        .filter(|h| h.output_len() == econtent.len())
    {
        return Ok((hash, econtent.to_vec(), "raw_digest".into()));
    }
    Err(format!(
        "无法识别 CMS econtent 中的摘要结构（长度 {} 字节）",
        econtent.len()
    ))
}

fn time_valid_unix(value: i64) -> i64 {
    if value.unsigned_abs() > 10_000_000_000 {
        value / 1000
    } else {
        value
    }
}

fn decode_pem_cert(text: &str) -> Option<Certificate> {
    let mut b64 = String::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("-----") {
            continue;
        }
        b64.push_str(t);
    }
    if b64.is_empty() {
        return None;
    }
    let der = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    Certificate::from_der(&der).ok()
}

fn verify_profile_block(
    source: &Source,
    sign: &HapSignBlocks,
    config: Option<&HapConfig>,
    signer_leaf_der: Option<&[u8]>,
    now_unix: i64,
) -> Option<ProfileVerification> {
    let block = sign.profile_block()?;
    let raw = match block.content(source) {
        Ok(r) => r,
        Err(e) => {
            return Some(ProfileVerification {
                status: CheckStatus::Failed,
                encoding: "unknown".into(),
                cms_signature: None,
                fields: None,
                consistency: None,
                detail: Some(format!("Profile 子块读取失败：{e}")),
            });
        }
    };
    let content = match super::sign::parse_profile_content(&raw) {
        Ok(c) => c,
        Err(e) => {
            return Some(ProfileVerification {
                status: CheckStatus::Failed,
                encoding: "unknown".into(),
                cms_signature: None,
                fields: None,
                consistency: None,
                detail: Some(format!("Profile 内容解析失败：{e}")),
            });
        }
    };
    let enc_str = match content.encoding {
        ProfileEncoding::Plain => "plain",
        ProfileEncoding::CmsDer => "cms_der",
        ProfileEncoding::CmsBer => "cms_ber",
    };
    let is_plain = matches!(content.encoding, ProfileEncoding::Plain);
    let cms_signature = if is_plain {
        None
    } else {
        match decode_signed_data(&raw) {
            Ok(sd) => Some(verify_cms(&sd, now_unix)),
            Err(e) => Some(CmsVerification {
                status: CheckStatus::Unsupported,
                signer_count: 0,
                signers: Vec::new(),
                detail: Some(format!("Profile CMS 解析失败：{e}")),
                first_signer_cert_der: None,
            }),
        }
    };

    let json: serde_json::Value = match serde_json::from_str(&content.text) {
        Ok(j) => j,
        Err(e) => {
            return Some(ProfileVerification {
                status: CheckStatus::Failed,
                encoding: enc_str.into(),
                cms_signature,
                fields: None,
                consistency: None,
                detail: Some(format!("Profile 不是有效 JSON：{e}")),
            });
        }
    };
    let obj_str = |ptr: &str| -> Option<String> {
        json.pointer(ptr)
            .and_then(|v| v.as_str().map(str::to_owned))
            .filter(|s| !s.is_empty())
    };
    let raw_type = obj_str("/type").unwrap_or_else(|| "debug".into());
    let is_release = raw_type == "release";
    let profile_type = if is_release { "release" } else { "debug" };
    let not_before_unix = json
        .pointer("/validity/not-before")
        .and_then(|v| v.as_i64())
        .map(time_valid_unix);
    let not_after_unix = json
        .pointer("/validity/not-after")
        .and_then(|v| v.as_i64())
        .map(time_valid_unix);
    let profile_valid_now = match (not_before_unix, not_after_unix) {
        (Some(nb), Some(na)) => Some(nb <= now_unix && now_unix <= na),
        _ => None,
    };
    let fields = ProfileFields {
        profile_type: profile_type.into(),
        distribution_type: json.pointer("/app-distribution-type").and_then(|v| {
            v.as_str()
                .map(str::to_owned)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        }),
        bundle_name: obj_str("/bundle-info/bundle-name"),
        profile_spec_version: json.pointer("/version-code").and_then(|v| v.as_i64()),
        version_name: obj_str("/version-name"),
        apl: obj_str("/bundle-info/apl"),
        not_before_unix,
        not_after_unix,
        valid_at_reference_time: profile_valid_now,
    };

    let bundle_name = fields.bundle_name.clone();
    let hap_bundle = config.map(|c| c.app.bundle_name.clone());
    let wildcard = bundle_name
        .as_deref()
        .map(|b| b == ".*" || b == "*")
        .unwrap_or(false);
    let bundle_match = match (&bundle_name, &hap_bundle) {
        (Some(b), Some(h)) => Some(wildcard || b == h),
        _ => None,
    };
    let cert_pem = if is_release {
        obj_str("/bundle-info/distribution-certificate")
            .or_else(|| obj_str("/bundle-info/development-certificate"))
    } else {
        obj_str("/bundle-info/development-certificate")
            .or_else(|| obj_str("/bundle-info/distribution-certificate"))
    };
    let (cert_exact_match, pubkey_match) = match (cert_pem.as_deref(), signer_leaf_der) {
        (Some(pem), Some(leaf_der)) => {
            match (decode_pem_cert(pem), Certificate::from_der(leaf_der).ok()) {
                (Some(pc), Some(leaf_c)) => {
                    let exact = pc
                        .to_der()
                        .ok()
                        .zip(leaf_c.to_der().ok())
                        .map(|(a, b)| a == b)
                        .unwrap_or(false);
                    let pk_ok = pc
                        .tbs_certificate
                        .subject_public_key_info
                        .to_der()
                        .ok()
                        .zip(leaf_c.tbs_certificate.subject_public_key_info.to_der().ok())
                        .map(|(a, b)| a == b);
                    (Some(exact), pk_ok)
                }
                _ => (Some(false), None),
            }
        }
        _ => (None, None),
    };

    let consistency = ProfileConsistency {
        bundle_name_matches_hap: bundle_match,
        wildcard_bundle_name: wildcard,
        certificate_matches_signer: cert_exact_match,
        public_key_matches_signer: pubkey_match,
    };

    let consistency_failed = consistency.bundle_name_matches_hap == Some(false)
        || consistency.certificate_matches_signer == Some(false);
    let profile_expired = fields.valid_at_reference_time == Some(false);
    let cms_status = cms_signature.as_ref().map(|c| c.status);

    let (status, detail) = if consistency_failed {
        let mut why = Vec::new();
        if consistency.bundle_name_matches_hap == Some(false) {
            why.push(format!(
                "Profile bundle-name ({}) 与 HAP module.json bundleName ({}) 不一致",
                fields.bundle_name.as_deref().unwrap_or("-"),
                config.map(|c| c.app.bundle_name.as_str()).unwrap_or("-")
            ));
        }
        if consistency.certificate_matches_signer == Some(false) {
            why.push("Profile 内声明的开发/发布证书与 HAP 签名叶子证书不一致".into());
        }
        (CheckStatus::Failed, Some(why.join("；")))
    } else if profile_expired {
        (
            CheckStatus::Failed,
            Some(format!(
                "Profile 已过有效期或尚未生效（not-before={}, not-after={}, 当前={}）",
                not_before_unix.unwrap_or(0),
                not_after_unix.unwrap_or(0),
                now_unix
            )),
        )
    } else if let Some(st) = cms_status {
        match st {
            CheckStatus::Verified => (
                if consistency.certificate_matches_signer == Some(true)
                    || consistency.public_key_matches_signer == Some(true)
                {
                    CheckStatus::Verified
                } else {
                    CheckStatus::Partial
                },
                if consistency.certificate_matches_signer != Some(true) {
                    Some(
                        "Profile CMS 签名通过，但未能确认 Profile 内证书与 HAP 签名证书一致".into(),
                    )
                } else {
                    None
                },
            ),
            CheckStatus::Failed => (
                CheckStatus::Failed,
                Some("Profile CMS 签名验证未通过".into()),
            ),
            _ => (
                CheckStatus::Unsupported,
                cms_signature.as_ref().and_then(|c| c.detail.clone()),
            ),
        }
    } else {
        (
            CheckStatus::Unsigned,
            Some("Profile 为明文格式（非 .p7b CMS 签名），已完成字段一致性检查".into()),
        )
    };

    Some(ProfileVerification {
        status,
        encoding: enc_str.into(),
        cms_signature,
        fields: Some(fields),
        consistency: Some(consistency),
        detail,
    })
}
