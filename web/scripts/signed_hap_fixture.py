"""Build real OpenSSL-signed OpenHarmony-format HAP fixtures for end-to-end tests.

Implements the official HAP V2/V3 signing block and 1 MiB chunk digest format as
verified against OpenHarmony `security_appverify` (`hap_signing_block_utils.cpp`,
`hap_verify_v2.cpp`) and cross-checked by `rust/core/tests/hap_verify.rs`.

All keys and certificates are ephemeral test keys generated locally with OpenSSL;
no production keys or private app packages are used.
"""
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import time

TEST_ABC_FIXTURE = "fieldless-o2.abc"


def _openssl(args):
    subprocess.run(["openssl", *args], check=True, capture_output=True)


def _u16(v):
    return struct.pack("<H", v)


def _u32(v):
    return struct.pack("<I", v)


def _u64(v):
    return struct.pack("<Q", v)


def _crc32(data: bytes) -> int:
    import zlib
    return zlib.crc32(data) & 0xFFFFFFFF


def _make_zip_parts(entries):
    local = bytearray()
    central = bytearray()
    data_offsets = {}
    for name, data in entries:
        offset = len(local)
        data_offsets[name] = offset + 30 + len(name.encode())
        crc = _crc32(data)
        local += _u32(0x04034B50) + _u16(20) + _u16(0) + _u16(0) + _u16(0) + _u16(0)
        local += _u32(crc) + _u32(len(data)) + _u32(len(data))
        local += _u16(len(name)) + _u16(0) + name.encode() + data

        central += _u32(0x02014B50) + _u16(20) + _u16(20) + _u16(0) + _u16(0) + _u16(0) + _u16(0)
        central += _u32(crc) + _u32(len(data)) + _u32(len(data))
        central += _u16(len(name)) + _u16(0) + _u16(0) + _u16(0) + _u16(0)
        central += _u32(0) + _u32(offset) + name.encode()
    return bytes(local), bytes(central), len(entries), data_offsets


def _make_eocd(cd_size, count, cd_offset, comment=b"e2e"):
    return (
        _u32(0x06054B50) + _u16(0) + _u16(0) + _u16(count) + _u16(count)
        + _u32(cd_size) + _u32(cd_offset) + _u16(len(comment)) + comment
    )


def _build_sign_block(sub_blocks, version):
    out = bytearray()
    offset = len(sub_blocks) * 12
    for kind, data in sub_blocks:
        out += _u32(kind) + _u32(len(data)) + _u32(offset)
        offset += len(data)
    for _, data in sub_blocks:
        out += data
    length = len(out) + 32
    out += _u32(len(sub_blocks)) + _u64(length)
    out += (b"HAP Sig Block 42" if version < 3 else b"<hap sign block>") + _u32(version)
    return bytes(out)


def _chunk_digest(data, sha384=False):
    prefix = b"\xa5" + _u32(len(data))
    h = hashlib.sha384 if sha384 else hashlib.sha256
    return h(prefix + data).digest()


def _compute_package_digest(local, central, eocd, optional_blocks, sha384=False):
    hashes = bytearray()
    count = 0
    for section in (local, central, eocd):
        for start in range(0, len(section), 1024 * 1024):
            hashes += _chunk_digest(section[start:start + 1024 * 1024], sha384)
            count += 1
    h = hashlib.sha384 if sha384 else hashlib.sha256
    return h(b"\x5a" + _u32(count) + bytes(hashes) + b"".join(optional_blocks)).digest()


def _cms_sign(work: Path, name: str, content: bytes, signer_crt: Path, signer_key: Path, chain_pem: Path, md="sha256"):
    in_path = work / f"{name}.bin"
    out_path = work / f"{name}.der"
    in_path.write_bytes(content)
    _openssl([
        "cms", "-sign", "-binary", "-in", str(in_path), "-outform", "DER",
        "-out", str(out_path), "-signer", str(signer_crt), "-inkey", str(signer_key),
        "-certfile", str(chain_pem), "-md", md, "-nodetach",
    ])
    return out_path.read_bytes()


def build_signed_hap(out_path: Path, work_dir: Path, abc_bytes: bytes, bundle_name="example.serve",
                     version=3, tamper=False, profile_bundle_override=None):
    """Create a signed HAP (ECDSA P-256 leaf, RSA chain root/intermediate, CMS .p7b Profile).

    Returns dict with paths and expected values for assertions.
    """
    work_dir.mkdir(parents=True, exist_ok=True)
    pki = work_dir / "pki"
    pki.mkdir(exist_ok=True)

    _openssl([
        "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", str(pki / "root.key"),
        "-out", str(pki / "root.crt"), "-subj", "/CN=E2E Test Root CA/O=ABCDE",
        "-days", "3650", "-sha256", "-addext", "basicConstraints=critical,CA:TRUE",
    ])
    ca_ext = pki / "ca.ext"
    ca_ext.write_text(
        "basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n"
        "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n"
    )
    _openssl([
        "req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", str(pki / "inter.key"),
        "-out", str(pki / "inter.csr"), "-subj", "/CN=E2E Test Intermediate CA/O=ABCDE",
    ])
    _openssl([
        "x509", "-req", "-in", str(pki / "inter.csr"), "-CA", str(pki / "root.crt"),
        "-CAkey", str(pki / "root.key"), "-CAcreateserial", "-out", str(pki / "inter.crt"),
        "-days", "2000", "-sha256", "-extfile", str(ca_ext),
    ])
    leaf_key = pki / "leaf.key"
    leaf_crt = pki / "leaf.crt"
    leaf_csr = pki / "leaf.csr"
    _openssl([
        "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
        "-keyout", str(leaf_key), "-out", str(leaf_csr), "-subj", "/CN=E2E Leaf ECDSA",
    ])
    leaf_ext = pki / "leaf.ext"
    leaf_ext.write_text(
        "basicConstraints=CA:FALSE\nkeyUsage=critical,digitalSignature\n"
        "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n"
    )
    _openssl([
        "x509", "-req", "-in", str(leaf_csr), "-CA", str(pki / "inter.crt"),
        "-CAkey", str(pki / "inter.key"), "-CAcreateserial", "-out", str(leaf_crt),
        "-days", "365", "-sha256", "-extfile", str(leaf_ext),
    ])
    chain_pem = pki / "chain.pem"
    chain_pem.write_text(
        (pki / "inter.crt").read_text() + (pki / "root.crt").read_text()
    )
    leaf_pem = leaf_crt.read_text()

    now = int(time.time())
    module_json = json.dumps({
        "app": {
            "bundleName": bundle_name, "icon": "$media:icon", "label": "E2E",
            "versionCode": 1, "versionName": "1.0.0",
        },
        "module": {
            "name": "entry", "type": "entry", "deviceTypes": ["phone"],
            "deliveryWithInstall": True, "installationFree": False,
        },
    }).encode()
    pad_bytes = bytes((i * 31 + (i >> 7)) & 0xFF for i in range(1_200_000))  # >1 MiB multi-chunk

    profile = {
        "version-code": 2, "version-name": "1.0", "uuid": "e2e-profile-uuid",
        "type": "release", "app-distribution-type": "enterprise",
        "bundle-info": {
            "developer-id": "e2e-dev", "bundle-name": profile_bundle_override or bundle_name,
            "distribution-certificate": leaf_pem, "apl": "normal", "app-feature": "hmos",
        },
        "validity": {"not-before": now - 3600, "not-after": now + 30 * 86400},
        "issuer": "e2e",
    }
    profile_block = _cms_sign(work_dir, "profile", json.dumps(profile).encode(), leaf_crt, leaf_key, chain_pem)
    property_block = b"e2e-property-block"

    local, central, count, data_offsets = _make_zip_parts([
        ("module.json", module_json),
        ("ets/modules.abc", abc_bytes),
        ("resources/raw/pad.bin", pad_bytes),
    ])
    cd_size = len(central)
    sign_offset = len(local)
    eocd_for_digest = _make_eocd(cd_size, count, sign_offset)
    digest = _compute_package_digest(local, central, eocd_for_digest, [profile_block, property_block])
    econtent = (
        _u32(1) + _u32(1) + _u32(8 + len(digest)) + _u32(0x201) + _u32(len(digest)) + digest
    )
    sig_cms = _cms_sign(work_dir, "hap-sign", econtent, leaf_crt, leaf_key, chain_pem)
    sign_block = _build_sign_block(
        [(0x20000000, sig_cms), (0x20000002, profile_block), (0x20000003, property_block)],
        version,
    )
    eocd_final = _make_eocd(cd_size, count, sign_offset + len(sign_block))
    zip_bytes = bytearray(local + sign_block + central + eocd_final)
    if tamper:
        pos = data_offsets["ets/modules.abc"] + 20
        zip_bytes[pos] ^= 0xFF

    out_path.write_bytes(bytes(zip_bytes))
    return {
        "path": out_path,
        "bundle_name": bundle_name,
        "version": version,
        "tamper": tamper,
    }


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description="Build OpenSSL-signed HAP test fixture")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--abc", type=Path, required=True)
    parser.add_argument("--bundle", default="example.serve")
    parser.add_argument("--version", type=int, default=3)
    parser.add_argument("--tamper", action="store_true")
    args = parser.parse_args()
    info = build_signed_hap(
        args.out, args.work, args.abc.read_bytes(),
        bundle_name=args.bundle, version=args.version, tamper=args.tamper,
    )
    print(json.dumps(info, default=str))
