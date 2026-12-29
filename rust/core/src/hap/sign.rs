//! HAP signing metadata parsing. Cryptographic verification lives in `super::verify`.
use super::{
    ByteRange, EndOfCentralDirectory, HapError, MAX_METADATA_BYTES, invalid, u32le, u64le,
};
use crate::source::{Source, check_range};
use cms::{cert::CertificateChoices, content_info::ContentInfo, signed_data::SignedData};
use der::{Decode, asn1::OctetString};
use serde::Serialize;

pub const SIGNATURE_SCHEME_V1_BLOCK_ID: u32 = 0x20000000;
pub const PROOF_OF_ROTATION_BLOCK_ID: u32 = 0x20000001;
pub const PROFILE_BLOCK_ID: u32 = 0x20000002;
pub const PROPERTY_BLOCK_ID: u32 = 0x20000003;
const MAGIC_V2: &[u8; 16] = b"HAP Sig Block 42";
const MAGIC_V3: &[u8; 16] = b"<hap sign block>";
#[derive(Debug, Clone, Serialize)]
pub struct SignBlock {
    pub block_type: u32,
    pub range: ByteRange,
}
impl SignBlock {
    pub fn content(&self, source: &Source) -> Result<Vec<u8>, HapError> {
        if self.range.length > MAX_METADATA_BYTES {
            return Err(HapError::Limit("signature payload exceeds 64 MiB".into()));
        }
        Ok(source.read(self.range.offset, self.range.length)?)
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct HapSignBlocks {
    pub range: ByteRange,
    pub header_range: ByteRange,
    pub version: u32,
    pub magic: String,
    pub blocks: Vec<SignBlock>,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum CodeSignStatus {
    Unimplemented,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum ProfileEncoding {
    Plain,
    CmsDer,
    CmsBer,
}
#[derive(Debug, Clone, Serialize)]
pub struct ProfileContent {
    pub encoding: ProfileEncoding,
    pub text: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct CertificateInfo {
    pub subject: String,
    pub issuer: String,
    pub serial_number_hex: String,
    /// Human-facing X.509 version (1, 2, or 3).
    pub version: u8,
}
impl HapSignBlocks {
    pub fn parse(source: &Source, eocd: &EndOfCentralDirectory) -> Result<Option<Self>, HapError> {
        let Some(header_offset) = eocd.central_directory.offset.checked_sub(32) else {
            return Ok(None);
        };
        let header = source.read(header_offset, 32)?;
        let magic = &header[12..28];
        if magic != MAGIC_V2 && magic != MAGIC_V3 {
            return Ok(None);
        }
        let version = u32le(&header, 28);
        if !((version < 3 && magic == MAGIC_V2) || (version == 3 && magic == MAGIC_V3)) {
            return Err(HapError::Unsupported(format!(
                "signing block version {version} and magic combination"
            )));
        }
        let count = u32le(&header, 0) as u64;
        let length = u64le(&header, 4);
        let offset = eocd
            .central_directory
            .offset
            .checked_sub(length)
            .ok_or_else(|| invalid("signing block size underflows archive"))?;
        let table_length = count
            .checked_mul(12)
            .ok_or_else(|| invalid("signing block table size overflow"))?;
        if length < 32 || table_length > length - 32 {
            return Err(invalid("signing block table overlaps footer"));
        }
        if table_length > MAX_METADATA_BYTES {
            return Err(HapError::Limit("signing block table exceeds 64 MiB".into()));
        }
        let table = source.read(offset, table_length)?;
        let mut blocks = Vec::new();
        for item in table.as_chunks::<12>().0 {
            let relative_offset = u32le(item, 8) as u64;
            let block_length = u32le(item, 4) as u64;
            if relative_offset < table_length {
                return Err(invalid("signature payload overlaps block table"));
            }
            check_range(length - 32, relative_offset, block_length)?;
            blocks.push(SignBlock {
                block_type: u32le(item, 0),
                range: ByteRange {
                    offset: offset + relative_offset,
                    length: block_length,
                },
            });
        }
        let mut ranges: Vec<_> = blocks
            .iter()
            .filter(|b| b.range.length != 0)
            .map(|b| b.range)
            .collect();
        ranges.sort_by_key(|r| r.offset);
        for pair in ranges.windows(2) {
            if pair[0].end()? > pair[1].offset {
                return Err(invalid("overlapping signature payloads"));
            }
        }
        Ok(Some(Self {
            range: ByteRange { offset, length },
            header_range: ByteRange {
                offset: header_offset,
                length: 32,
            },
            version,
            magic: String::from_utf8_lossy(magic).into_owned(),
            blocks,
        }))
    }
    pub fn blocks_of_type(&self, block_type: u32) -> impl Iterator<Item = &SignBlock> {
        self.blocks
            .iter()
            .filter(move |b| b.block_type == block_type)
    }
    pub fn block(&self, block_type: u32) -> Option<&SignBlock> {
        self.blocks_of_type(block_type).next()
    }
    pub fn signature_scheme_block(&self) -> Option<&SignBlock> {
        self.block(SIGNATURE_SCHEME_V1_BLOCK_ID)
    }
    pub fn property_block(&self) -> Option<&SignBlock> {
        self.block(PROPERTY_BLOCK_ID)
    }
    pub fn profile_block(&self) -> Option<&SignBlock> {
        self.block(PROFILE_BLOCK_ID)
    }
    pub fn check_code_sign(&self) -> CodeSignStatus {
        // fs-verity code-sign page Merkle block (HAP-08) remains a separate capability.
        // HAP package integrity, CMS signatures and Profile verification use `verify_hap`.
        CodeSignStatus::Unimplemented
    }
    pub fn profile_content(&self, source: &Source) -> Result<Option<ProfileContent>, HapError> {
        let Some(block) = self.profile_block() else {
            return Ok(None);
        };
        parse_profile_content(&block.content(source)?).map(Some)
    }
    pub fn certificates(&self, source: &Source) -> Result<Vec<CertificateInfo>, HapError> {
        let Some(block) = self.signature_scheme_block() else {
            return Ok(Vec::new());
        };
        parse_certificates(&block.content(source)?)
    }
}
fn signed_data_der(bytes: &[u8]) -> Result<SignedData, HapError> {
    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return Err(HapError::Limit("CMS payload exceeds 64 MiB".into()));
    }
    let info =
        ContentInfo::from_der(bytes).map_err(|e| HapError::Cms(format!("ContentInfo DER: {e}")))?;
    if info.content_type.to_string() != "1.2.840.113549.1.7.2" {
        return Err(HapError::Cms(format!(
            "expected signedData OID; got {}",
            info.content_type
        )));
    }
    info.content
        .decode_as::<SignedData>()
        .map_err(|e| HapError::Cms(format!("SignedData DER: {e}")))
}
pub(crate) fn signed_data(bytes: &[u8]) -> Result<(SignedData, ProfileEncoding), HapError> {
    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return Err(HapError::Limit("CMS payload exceeds 64 MiB".into()));
    }
    match signed_data_der(bytes) {
        Ok(data) => Ok((data, ProfileEncoding::CmsDer)),
        Err(der_error) => {
            let normalized = super::ber::normalize(bytes)
                .map_err(|ber_error| HapError::Cms(format!("{der_error}; {ber_error}")))?;
            signed_data_der(&normalized)
                .map(|data| (data, ProfileEncoding::CmsBer))
                .map_err(|error| HapError::Cms(format!("{der_error}; normalized BER: {error}")))
        }
    }
}
/// Extracts plain UTF-8 profiles or CMS content. A leading ASN.1 SEQUENCE is
/// parsed as CMS so malformed signed data cannot silently become plain text.
/// Plain content is returned unchanged; JSON interpretation belongs to the caller.
pub fn parse_profile_content(bytes: &[u8]) -> Result<ProfileContent, HapError> {
    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return Err(HapError::Limit("profile exceeds 64 MiB".into()));
    }
    if bytes.first() != Some(&0x30) {
        let text = std::str::from_utf8(bytes)
            .map_err(|e| HapError::Cms(format!("plain profile is not UTF-8: {e}")))?;
        return Ok(ProfileContent {
            encoding: ProfileEncoding::Plain,
            text: text.into(),
        });
    }
    let (data, encoding) = signed_data(bytes)?;
    let content = data
        .encap_content_info
        .econtent
        .ok_or_else(|| HapError::Cms("profile SignedData has no encapsulated content".into()))?;
    let octets = content
        .decode_as::<OctetString>()
        .map_err(|e| HapError::Cms(format!("profile content is not an OCTET STRING: {e}")))?;
    let text = String::from_utf8(octets.as_bytes().to_vec())
        .map_err(|e| HapError::Cms(format!("profile content is not UTF-8: {e}")))?;
    Ok(ProfileContent { encoding, text })
}
pub fn parse_certificates(bytes: &[u8]) -> Result<Vec<CertificateInfo>, HapError> {
    let (data, _) = signed_data(bytes)?;
    let mut certificates = Vec::new();
    if let Some(set) = data.certificates {
        for choice in set.0.iter() {
            match choice {
                CertificateChoices::Certificate(c) => {
                    let tbs = &c.tbs_certificate;
                    certificates.push(CertificateInfo {
                        subject: tbs.subject.to_string(),
                        issuer: tbs.issuer.to_string(),
                        serial_number_hex: tbs
                            .serial_number
                            .as_bytes()
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect(),
                        version: tbs.version as u8 + 1,
                    });
                }
                CertificateChoices::Other(other) => {
                    return Err(HapError::Unsupported(format!(
                        "CMS certificate format {}",
                        other.other_cert_format
                    )));
                }
            }
        }
    }
    Ok(certificates)
}
