//! Small, structurally valid ABC fixtures; no compiler or Gradle dependency.
use abcde::{Decompiled, abc::Abc, isa::Isa};
use std::process::Command;

fn uleb(bytes: &mut Vec<u8>, mut value: u32) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        bytes.push(byte | if value == 0 { 0 } else { 0x80 });
        if value == 0 {
            break;
        }
    }
}
fn string(bytes: &mut Vec<u8>, text: &str) -> u32 {
    let offset = bytes.len() as u32;
    uleb(bytes, (text.encode_utf16().count() as u32) << 1);
    for unit in text.encode_utf16() {
        match unit {
            1..=0x7f => bytes.push(unit as u8),
            0..=0x7ff => {
                bytes.extend_from_slice(&[0xc0 | (unit >> 6) as u8, 0x80 | (unit & 0x3f) as u8])
            }
            _ => bytes.extend_from_slice(&[
                0xe0 | (unit >> 12) as u8,
                0x80 | ((unit >> 6) & 0x3f) as u8,
                0x80 | (unit & 0x3f) as u8,
            ]),
        }
    }
    bytes.push(0);
    offset
}
fn patch(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

pub fn fixture(
    code: &[u8],
    num_vregs: u32,
    num_args: u32,
    strings: &[&str],
    exception: bool,
) -> Vec<u8> {
    let tries = if exception {
        vec![(0, code.len() as u32, 0, 0, code.len() as u32)]
    } else {
        vec![]
    };
    fixture_with_tries(code, num_vregs, num_args, strings, &tries)
}

/// Entries are serialized in the supplied (start, length, type, handler, size) order.
pub fn fixture_with_tries(
    code: &[u8],
    num_vregs: u32,
    num_args: u32,
    strings: &[&str],
    tries: &[(u32, u32, u32, u32, u32)],
) -> Vec<u8> {
    let mut bytes = vec![0; 104 + strings.len() * 4];
    bytes[..8].copy_from_slice(b"PANDA\0\0\0");
    bytes[12..16].copy_from_slice(&[13, 0, 1, 0]);
    let class_offset = string(&mut bytes, "LFixture;");
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&[0, 0, 1, 0]); // flags, field count, method count, end tags
    let method_offset = bytes.len();
    bytes.extend_from_slice(&[0; 8]);
    bytes.extend_from_slice(&[0, 1]); // index data, code tag
    let code_pointer = bytes.len();
    bytes.extend_from_slice(&[0; 4]);
    bytes.push(0);
    let code_offset = bytes.len() as u32;
    uleb(&mut bytes, num_vregs);
    uleb(&mut bytes, num_args);
    uleb(&mut bytes, code.len() as u32);
    uleb(&mut bytes, tries.len() as u32);
    bytes.extend_from_slice(code);
    for &(start, length, type_index, handler, size) in tries {
        for value in [start, length, 1, type_index, handler, size] {
            uleb(&mut bytes, value);
        }
    }
    let name_offset = string(&mut bytes, "fixture");
    for (index, text) in strings.iter().enumerate() {
        let offset = string(&mut bytes, text);
        patch(&mut bytes, 104 + index * 4, offset);
    }
    let size = bytes.len() as u32;
    for (offset, value) in [
        (16, size),
        (28, 1),
        (32, 100),
        (52, 1),
        (56, 60),
        (60, class_offset),
        (64, size),
        (76, strings.len() as u32),
        (80, 104),
        (100, class_offset),
        (method_offset + 4, name_offset),
        (code_pointer, code_offset),
    ] {
        patch(&mut bytes, offset, value);
    }
    bytes[44..52].fill(0xff); // retired literal index header
    bytes[84..100].fill(0xff); // retired field/prototype indices
    bytes
}

pub fn decompile(code: &[u8], num_vregs: u32, num_args: u32, strings: &[&str]) -> Decompiled {
    let abc = Abc::parse(fixture(code, num_vregs, num_args, strings, false)).unwrap();
    let isa = Isa::load().unwrap();
    abcde::decompile(&abc, &abc.methods[0], &isa).unwrap()
}

/// Node is required. ABCDE_NODE may select an absolute executable path.
/// The VM timeout also prevents a broken generated loop from hanging the test suite.
pub fn execute(result: &Decompiled, assertions: &str) {
    let assertions = assertions.replace("$FN", &result.lowered.function.name);
    let simplified = result.simplified_source().unwrap();
    for source in [&result.source, &simplified] {
        let script = format!(
            "const assert = require('node:assert/strict');\n{}\n{}",
            source, assertions
        );
        let wrapper = format!(
            "require('node:vm').runInNewContext({}, {{require}}, {{timeout: 2000}})",
            serde_json::to_string(&script).unwrap()
        );
        let node = std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into());
        let output = Command::new(&node).args(["-e", &wrapper]).output()
        .unwrap_or_else(|e| panic!("Node is required for execution tests; install node or set ABCDE_NODE ({node:?}): {e}"));
        assert!(
            output.status.success(),
            "Node execution failed:\n{}\nGenerated source:\n{}",
            String::from_utf8_lossy(&output.stderr),
            source
        );
    }
}
