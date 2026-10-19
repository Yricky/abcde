//! Bounded BER-to-DER framing for CMS. This is encoding normalization, not verification.
//! X.509 and CMS field semantics are still checked by the RustCrypto decoders.
use super::{HapError, MAX_METADATA_BYTES};

fn error(message: &str) -> HapError {
    HapError::Cms(format!("BER: {message}"))
}

pub(super) fn normalize(bytes: &[u8]) -> Result<Vec<u8>, HapError> {
    let mut at = 0;
    let mut nodes = 0;
    let result = value(bytes, &mut at, 0, &mut nodes)?;
    if at != bytes.len() {
        return Err(error("trailing bytes"));
    }
    Ok(result)
}
fn length(bytes: &[u8], at: &mut usize) -> Result<Option<usize>, HapError> {
    let first = *bytes.get(*at).ok_or_else(|| error("missing length"))?;
    *at += 1;
    if first == 0x80 {
        return Ok(None);
    }
    if first < 0x80 {
        return Ok(Some(first as usize));
    }
    let count = (first & 0x7f) as usize;
    if count > 8 || count > bytes.len() - *at {
        return Err(error("invalid long length"));
    }
    let mut length = 0usize;
    for byte in &bytes[*at..*at + count] {
        length = length
            .checked_mul(256)
            .and_then(|n| n.checked_add(*byte as usize))
            .ok_or_else(|| error("length overflow"))?;
    }
    *at += count;
    Ok(Some(length))
}
fn value(
    bytes: &[u8],
    at: &mut usize,
    depth: usize,
    nodes: &mut usize,
) -> Result<Vec<u8>, HapError> {
    if depth > 64 || *nodes >= 100_000 {
        return Err(HapError::Limit(
            "CMS BER depth exceeds 64 or node count exceeds 100,000".into(),
        ));
    }
    *nodes += 1;
    let tag_start = *at;
    let tag = *bytes.get(*at).ok_or_else(|| error("missing tag"))?;
    *at += 1;
    if tag == 0 {
        return Err(error("unexpected end-of-contents"));
    }
    if tag & 0x1f == 0x1f {
        let mut tag_bytes = 0;
        loop {
            let byte = *bytes.get(*at).ok_or_else(|| error("truncated high tag"))?;
            *at += 1;
            tag_bytes += 1;
            if tag_bytes > 5 {
                return Err(error("high tag exceeds supported width"));
            }
            if tag_bytes == 1 && byte & 0x7f == 0 {
                return Err(error("non-minimal high tag"));
            }
            if byte & 0x80 == 0 {
                break;
            }
        }
    }
    let tag_end = *at;
    let length = length(bytes, at)?;
    let end = match length {
        Some(length) => Some(
            at.checked_add(length)
                .filter(|n| *n <= bytes.len())
                .ok_or_else(|| error("value exceeds enclosing boundary"))?,
        ),
        None => None,
    };
    let mut body;
    let mut normalized_tag = bytes[tag_start..tag_end].to_vec();
    if tag & 0x20 == 0 {
        let end = end.ok_or_else(|| error("primitive value has indefinite length"))?;
        body = bytes[*at..end].to_vec();
        *at = end;
        if tag == 1 {
            if body.len() != 1 {
                return Err(error("invalid BOOLEAN length"));
            }
            if body[0] != 0 {
                body[0] = 0xff;
            }
        }
    } else {
        let mut children = Vec::new();
        loop {
            if let Some(end) = end {
                if *at == end {
                    break;
                }
                if *at > end {
                    return Err(error("child exceeds constructed boundary"));
                }
                children.push(value(&bytes[..end], at, depth + 1, nodes)?);
            } else {
                if bytes.get(*at..at.saturating_add(2)) == Some(&[0, 0]) {
                    *at += 2;
                    break;
                }
                children.push(value(bytes, at, depth + 1, nodes)?);
            }
        }
        body = Vec::new();
        if tag == 0x24 {
            // BER permits fragmented/indefinite OCTET STRING content in CMS.
            normalized_tag[0] = 4;
            for child in children {
                if child.first() != Some(&4) {
                    return Err(error("constructed OCTET STRING contains another tag"));
                }
                let mut p = 1;
                let size = length_of_child(&child, &mut p)?;
                body.extend_from_slice(&child[p..p + size]);
            }
        } else {
            if tag == 0x31 {
                children.sort();
            }
            for child in children {
                body.extend(child);
            }
        }
    }
    if body.len() as u64 > MAX_METADATA_BYTES {
        return Err(HapError::Limit("CMS BER content exceeds 64 MiB".into()));
    }
    let mut out = normalized_tag;
    if body.len() < 128 {
        out.push(body.len() as u8);
    } else {
        let encoded = (body.len() as u64).to_be_bytes();
        let start = encoded.iter().position(|b| *b != 0).unwrap_or(7);
        out.push(0x80 | (8 - start) as u8);
        out.extend_from_slice(&encoded[start..]);
    }
    out.extend(body);
    Ok(out)
}
fn length_of_child(bytes: &[u8], at: &mut usize) -> Result<usize, HapError> {
    length(bytes, at)?.ok_or_else(|| error("normalized child retained indefinite length"))
}
