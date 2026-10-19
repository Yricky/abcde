use abcde::{
    browse::*,
    isa::Isa,
    source::{ByteSource, ReadError, Source},
};
use std::{cell::Cell, rc::Rc};

fn u32_at(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn word(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}
fn uleb(bytes: &mut Vec<u8>, mut value: u32) {
    loop {
        let b = (value & 127) as u8;
        value >>= 7;
        bytes.push(b | if value == 0 { 0 } else { 128 });
        if value == 0 {
            break;
        }
    }
}
fn string(bytes: &mut Vec<u8>, value: &str) -> u32 {
    let offset = bytes.len() as u32;
    uleb(bytes, ((value.len() as u32) * 2) | 1);
    bytes.extend_from_slice(value.as_bytes());
    bytes.push(0);
    offset
}
fn finish(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes[..8].copy_from_slice(b"PANDA\0\0\0");
    bytes[12..16].copy_from_slice(&[13, 0, 1, 0]);
    let size = bytes.len() as u32;
    u32_at(&mut bytes, 16, size);
    bytes
}
struct Fixture {
    bytes: Vec<u8>,
    class: u32,
    foreign: u32,
    field: u32,
    method: u32,
    annotation: u32,
    params: u32,
    proto: u32,
    code: u32,
    debug: u32,
    lnp: u32,
    literals: u32,
    typed: u32,
    module: u32,
    name: u32,
}
fn fixture() -> Fixture {
    let mut b = vec![0; 132];
    let name = string(&mut b, "member");
    let source = string(&mut b, "source.ts");
    let param = string(&mut b, "arg");
    let request = string(&mut b, "@ohos:app");
    let export = string(&mut b, "default");
    let proto = b.len() as u32;
    b.extend_from_slice(&0x71u16.to_le_bytes());
    let annotation = b.len() as u32;
    b.extend_from_slice(&[0, 0, 1, 0]);
    word(&mut b, name);
    word(&mut b, source);
    b.push(b'C');
    let params = b.len() as u32;
    word(&mut b, 2);
    word(&mut b, 1);
    word(&mut b, annotation);
    word(&mut b, 0);
    let code = b.len() as u32;
    b.extend_from_slice(&[1, 3, 2, 1, 68, 0x21, 0, 2, 1, 0, 0, 2]);
    let mut cp = vec![0x7e, 3];
    uleb(&mut cp, param);
    uleb(&mut cp, source);
    uleb(&mut cp, source);
    let debug = b.len() as u32;
    uleb(&mut b, 10);
    uleb(&mut b, 2);
    uleb(&mut b, param);
    uleb(&mut b, 0);
    uleb(&mut b, cp.len() as u32);
    b.extend_from_slice(&cp);
    uleb(&mut b, 0);
    let lnp = b.len() as u32;
    b.extend_from_slice(&[2, 11, 3, 0x7f, 9, 255, 0]);
    let literals = b.len() as u32;
    word(&mut b, 4);
    b.push(5);
    word(&mut b, source);
    b.push(0x18);
    word(&mut b, literals);
    let typed = b.len() as u32;
    word(&mut b, 1);
    b.push(0x15);
    word(&mut b, 2);
    word(&mut b, source);
    word(&mut b, name);
    let module = b.len() as u32;
    word(&mut b, 0);
    word(&mut b, 1);
    word(&mut b, request);
    word(&mut b, 1);
    word(&mut b, name);
    word(&mut b, export);
    b.extend_from_slice(&0u16.to_le_bytes());
    word(&mut b, 1);
    word(&mut b, param);
    b.extend_from_slice(&0u16.to_le_bytes());
    word(&mut b, 2);
    word(&mut b, name);
    word(&mut b, export);
    word(&mut b, name);
    word(&mut b, param);
    word(&mut b, 1);
    word(&mut b, export);
    word(&mut b, name);
    b.extend_from_slice(&0u16.to_le_bytes());
    word(&mut b, 1);
    b.extend_from_slice(&0u16.to_le_bytes());
    let class = string(&mut b, "LC;");
    word(&mut b, 0);
    b.extend_from_slice(&[1, 1, 1, 2, 0, 7]);
    word(&mut b, source);
    b.push(3);
    word(&mut b, annotation);
    b.push(0);
    let field = b.len() as u32;
    b.extend_from_slice(&[0, 0, 1, 0]);
    word(&mut b, name);
    b.extend_from_slice(&[9, 1, 0x7f, 4]);
    word(&mut b, annotation);
    b.push(0);
    let method = b.len() as u32;
    b.extend_from_slice(&[0, 0, 0, 0]);
    word(&mut b, name);
    uleb(&mut b, 0x030002);
    b.push(1);
    word(&mut b, code);
    b.push(5);
    word(&mut b, debug);
    b.push(4);
    word(&mut b, params);
    b.push(6);
    word(&mut b, annotation);
    b.push(0);
    let foreign = string(&mut b, "LForeign;");
    let size = b.len() as u32;
    u32_at(&mut b, 20, foreign);
    u32_at(&mut b, 24, size - foreign);
    u32_at(&mut b, 28, 2);
    u32_at(&mut b, 32, 100);
    u32_at(&mut b, 36, 1);
    u32_at(&mut b, 40, 128);
    u32_at(&mut b, 52, 1);
    u32_at(&mut b, 56, 60);
    u32_at(&mut b, 60, 132);
    u32_at(&mut b, 64, size);
    u32_at(&mut b, 68, 2);
    u32_at(&mut b, 72, 108);
    u32_at(&mut b, 76, 2);
    u32_at(&mut b, 80, 116);
    u32_at(&mut b, 92, 1);
    u32_at(&mut b, 96, 124);
    u32_at(&mut b, 100, class);
    u32_at(&mut b, 104, foreign);
    u32_at(&mut b, 108, class);
    u32_at(&mut b, 112, 6);
    u32_at(&mut b, 116, name);
    u32_at(&mut b, 120, literals);
    u32_at(&mut b, 124, proto);
    u32_at(&mut b, 128, lnp);
    Fixture {
        bytes: finish(b),
        class,
        foreign,
        field,
        method,
        annotation,
        params,
        proto,
        code,
        debug,
        lnp,
        literals,
        typed,
        module,
        name,
    }
}
#[test]
fn headers_indexes_foreign_fields_methods_tags_and_prototype() {
    let f = fixture();
    let browser = AbcBrowser::parse(f.bytes).unwrap();
    let header = browser.header().unwrap();
    assert_eq!(header.version_string, "13.0.1.0");
    assert_eq!(header.magic, *b"PANDA\0\0\0");
    assert_eq!(
        browser.index_entries(header.classes, 0, 2).unwrap(),
        vec![f.class, f.foreign]
    );
    assert!(browser.index_entries(header.classes, 2, 1).is_err());
    let region = browser.region(0).unwrap();
    assert_eq!(region.prototypes.count, 1);
    assert_eq!(browser.resolve_msl(f.method, 0).unwrap(), f.name);
    let class = browser.class(f.class).unwrap();
    assert_eq!(class.name, "C");
    assert_eq!(class.access_flags, Some(1));
    assert_eq!(class.tags.len(), 3);
    assert_eq!(class.fields[0].range.start, f.field);
    assert_eq!(class.fields[0].value(), Some(u32::MAX));
    assert_eq!(class.fields[0].field_type.primitive, Some("u32"));
    assert_eq!(class.methods[0].range.start, f.method);
    assert_eq!(class.methods[0].header_index, 2);
    assert_eq!(class.methods[0].function_kind, 3);
    assert_eq!(
        class.methods[0].reference(ObjectKind::Code).unwrap().offset,
        f.code
    );
    assert_eq!(class.methods[0].prototype.unwrap().offset, f.proto);
    assert!(browser.class(f.foreign).unwrap().foreign);
    assert!(browser.class(f.foreign).unwrap().fields.is_empty());
    let proto = browser.prototype(f.proto).unwrap();
    assert_eq!(proto.return_type, "void");
    assert_eq!(proto.parameter_types, vec!["i32"]);
    assert!(browser.is_valid_offset(f.name));
    assert!(!browser.is_valid_offset(59));
}
#[test]
fn annotations_are_indirect_and_retain_unknown_type_tags() {
    let f = fixture();
    let mut bytes = f.bytes;
    let browser = AbcBrowser::parse(bytes.clone()).unwrap();
    let anno = browser.annotation(f.annotation).unwrap();
    assert_eq!(anno.elements[0].name, "member");
    assert_eq!(anno.elements[0].type_name, "string");
    assert_eq!(anno.elements[0].reference.unwrap().kind, ObjectKind::String);
    let params = browser.parameter_annotations(f.params).unwrap();
    assert_eq!(params.parameters[0][0].offset, f.annotation);
    assert!(params.parameters[1].is_empty());
    bytes[f.annotation as usize + 12] = b'?';
    let browser = AbcBrowser::parse(bytes).unwrap();
    let anno = browser.annotation(f.annotation).unwrap();
    assert_eq!(anno.elements[0].type_tag, b'?');
    assert!(anno.elements[0].reference.is_none());
}
#[test]
fn code_is_lazy_and_debug_handles_signed_deltas_and_unsigned_special_opcodes() {
    let f = fixture();
    let browser = AbcBrowser::parse(f.bytes).unwrap();
    let code = browser.code(f.code).unwrap();
    assert_eq!(code.tries[0].catches[0].handler_pc, 0);
    assert_eq!(
        browser.read_range(code.instructions).unwrap(),
        vec![68, 0x21]
    );
    let info = browser.debug_info(f.debug).unwrap();
    assert_eq!(info.parameter_names, vec![Some("arg".into()), None]);
    assert_eq!(info.line_number_program_offset, Some(f.lnp));
    let state = browser.line_number_program(&info).unwrap();
    assert_eq!(state.events[0].line, 8);
    assert_eq!(state.events[0].column, 3);
    assert!(matches!(
        state.events[1].event,
        DebugEventKind::StartLocal { register: -1, .. }
    ));
    assert_eq!(state.events.last().unwrap().address, 16);
    assert_eq!(state.events.last().unwrap().line, 7);
    let rows = browser
        .disassemble(f.method, &Isa::load().unwrap())
        .unwrap();
    assert_eq!(rows[0].text, "mov FunctionObject, NewTarget");
    assert_eq!(rows[0].raw_hex, "4421");
    assert_eq!(rows[0].line, Some(8));
    for token in &rows[0].tokens {
        assert_eq!(&rows[0].text[token.byte_start..token.byte_end], token.text);
    }
}
#[test]
fn literals_modules_raw_slots_urls_and_cycle_safe_ranges() {
    let f = fixture();
    let browser = AbcBrowser::parse(f.bytes).unwrap();
    let literal = browser.literal_array(f.literals).unwrap();
    assert_eq!(literal.values.len(), 2);
    let typed = browser.literal_array(f.typed).unwrap();
    let values = browser.typed_array_values(&typed.values[0], 0, 2).unwrap();
    assert_eq!(values[0].string.as_ref().unwrap().value, "source.ts");
    let module = browser.module(f.module).unwrap();
    assert_eq!(module.module_requests, vec!["@ohos:app"]);
    assert_eq!(module.entries.len(), 6);
    assert_eq!(module.entries[0].slot, Some(0));
    assert_eq!(module.entries[1].slot, Some(1));
    assert_eq!(module.entries[2].slot, module.entries[3].slot);
    assert_eq!(module.entries[4].export_name.as_deref(), Some("default"));
    assert!(module.export_name().is_none());
    let url = OhmUrl::parse("@normalized:N&&&foo&1");
    assert!(url.is_abc_module);
    assert_eq!(url.normalized_parts, vec!["N", "", "", "foo", "1"]);
    assert!(OhmUrl::parse("@app:lib.so").is_native_module);
    let root = Reference {
        kind: ObjectKind::LiteralArray,
        offset: f.literals,
    };
    let isa = Isa::load().unwrap();
    let graph = browser
        .ranges(root, None, &isa, RangeLimits::default())
        .unwrap();
    assert_eq!(graph.nodes.len(), 2);
    assert_eq!(
        graph.unique_bytes,
        u64::from(literal.range.len())
            + u64::from(
                browser
                    .string(graph.nodes[1].object.offset)
                    .unwrap()
                    .range
                    .len()
            )
    );
    assert!(
        browser
            .ranges(
                root,
                None,
                &isa,
                RangeLimits {
                    max_objects: 1,
                    max_depth: 10
                }
            )
            .is_err()
    );
}
#[test]
fn checksum_and_source_failures_propagate() {
    let f = fixture();
    let browser = AbcBrowser::parse(f.bytes.clone()).unwrap();
    let checksum = browser.checksum().unwrap();
    assert!(!checksum.matches);
    let mut bytes = f.bytes;
    u32_at(&mut bytes, 8, checksum.actual);
    let browser = AbcBrowser::parse(bytes.clone()).unwrap();
    assert!(browser.checksum().unwrap().matches);
    struct Failing {
        bytes: Vec<u8>,
        fail: Rc<Cell<bool>>,
    }
    impl ByteSource for Failing {
        fn len(&self) -> u64 {
            self.bytes.len() as u64
        }
        fn read_exact_at(&self, offset: u64, out: &mut [u8]) -> Result<(), ReadError> {
            if self.fail.get() {
                return Err(ReadError::Changed);
            }
            out.copy_from_slice(&self.bytes[offset as usize..offset as usize + out.len()]);
            Ok(())
        }
    }
    let fail = Rc::new(Cell::new(false));
    let browser = AbcBrowser::from_source(Source::new(Failing {
        bytes,
        fail: fail.clone(),
    }))
    .unwrap();
    fail.set(true);
    assert!(
        browser
            .checksum()
            .unwrap_err()
            .downcast_ref::<ReadError>()
            .is_some()
    );
    assert!(browser.class(f.class).is_err());
    fail.set(false);
    assert_eq!(browser.class(f.class).unwrap().name, "C");
}
#[test]
fn fail_closed_on_bad_tags_counts_pool_bounds_and_truncated_shorty() {
    let f = fixture();
    let mut b = f.bytes.clone();
    b[f.field as usize + 9] = 99;
    assert!(AbcBrowser::parse(b).unwrap().field(f.field).is_err());
    let mut b = f.bytes.clone();
    u32_at(&mut b, f.params as usize, u32::MAX);
    assert!(
        AbcBrowser::parse(b)
            .unwrap()
            .parameter_annotations(f.params)
            .is_err()
    );
    let mut b = f.bytes.clone();
    b[f.proto as usize] = 0x0f;
    assert!(AbcBrowser::parse(b).unwrap().prototype(f.proto).is_err());
    let mut b = vec![0; 60];
    b.extend_from_slice(&[1, 0, 1, 0x80, 0]);
    let browser = AbcBrowser::parse(finish(b)).unwrap();
    assert!(browser.debug_info(60).is_err());
    let mut b = vec![0; 60];
    b.extend_from_slice(&[0x11, 0x11]);
    let browser = AbcBrowser::parse(finish(b)).unwrap();
    assert!(browser.prototype(60).is_err());
}
#[test]
fn scope_names_and_full_isa_descriptions() {
    let scope = ScopeInfo::parse("#~@0^a>#hello", &[Some("MyClass".into())])
        .unwrap()
        .unwrap();
    assert_eq!(scope.layers[0].name, "MyClass");
    assert_eq!(scope.layers[0].index, Some(10));
    assert_eq!(scope.decorated_name, "hello");
    assert_eq!(
        ScopeInfo::parse("#=#", &[])
            .unwrap()
            .unwrap()
            .decorated_name,
        "constructor"
    );
    assert!(ScopeInfo::parse("#~@>#foo", &[]).unwrap().is_none());
    let descriptions = instruction_descriptions().unwrap();
    assert!(descriptions.len() > 300);
    assert!(
        descriptions
            .iter()
            .any(|d| d.name == "mov" && d.width_bytes == 2)
    );
    assert!(isa_schema().unwrap()["chapters"].is_array());
}

/// Opt-in private compatibility evidence. Only aggregate counts are printed;
/// external fixtures and recovered application data never enter the repository.
#[test]
#[ignore = "requires ABC_BROWSE_FIXTURE pointing to a private supported ABC"]
fn private_fixture_browse_sample() {
    let path = std::env::var_os("ABC_BROWSE_FIXTURE").expect("ABC_BROWSE_FIXTURE");
    let browser = AbcBrowser::parse(std::fs::read(path).unwrap()).unwrap();
    let header = browser.header().unwrap();
    let isa = Isa::load().unwrap();
    let indices = browser
        .index_entries(header.classes, 0, header.classes.count.min(100))
        .unwrap();
    let mut methods = 0;
    let mut debug = 0;
    let mut asm = 0;
    let mut modules = 0;
    let mut literals = 0;
    for offset in indices {
        let class = browser.class(offset).unwrap();
        if let Some(reference) = browser.record_metadata(&class, "moduleRecordIdx").unwrap() {
            browser.module(reference.offset).unwrap();
            modules += 1;
        }
        if let Some(reference) = browser.record_metadata(&class, "scopeNames").unwrap() {
            browser.literal_array(reference.offset).unwrap();
            literals += 1;
        }
        for method in class.methods {
            methods += 1;
            if let Some(reference) = method.reference(ObjectKind::DebugInfo) {
                let info = browser.debug_info(reference.offset).unwrap();
                browser.line_number_program(&info).unwrap();
                debug += 1;
            }
            if asm < 50 && method.reference(ObjectKind::Code).is_some() {
                browser.disassemble(method.range.start, &isa).unwrap();
                asm += 1;
            }
        }
    }
    assert!(browser.checksum().unwrap().matches);
    eprintln!(
        "browse sample: methods={methods}, debug={debug}, asm={asm}, modules={modules}, scope_literals={literals}"
    );
}

#[test]
fn reserved_modern_tables_are_retained_and_never_read_as_counts() {
    let f = fixture();
    let mut b = f.bytes;
    for offset in [44, 48, 84, 88, 92, 96] {
        u32_at(&mut b, offset, u32::MAX);
    }
    let browser = AbcBrowser::parse(b).unwrap();
    assert!(!browser.header().unwrap().literals.is_available());
    let region = browser.region(0).unwrap();
    assert!(!region.fields.is_available());
    assert!(!region.prototypes.is_available());
    assert!(browser.method(f.method).unwrap().prototype.is_none());
    assert!(browser.index_entries(region.prototypes, 0, 1).is_err());
}
#[test]
fn foreign_fields_and_methods_have_no_tag_stream() {
    let f = fixture();
    let mut b = f.bytes;
    let field = b.len() as u32;
    b.extend_from_slice(&[0, 0, 1, 0]);
    word(&mut b, f.name);
    b.push(9);
    let method = b.len() as u32;
    b.extend_from_slice(&[0, 0, 0, 0]);
    word(&mut b, f.name);
    b.push(0);
    let end = b.len() as u32;
    u32_at(&mut b, 24, end - f.foreign);
    u32_at(&mut b, 64, end);
    let browser = AbcBrowser::parse(finish(b)).unwrap();
    let field = browser.field(field).unwrap();
    assert!(field.foreign);
    assert!(field.tags.is_empty());
    assert_eq!(field.access_flags, 9);
    let method = browser.method(method).unwrap();
    assert!(method.foreign);
    assert!(method.tags.is_empty());
    assert_eq!(method.range.end, end);
}
#[test]
fn signed_debug_word_extremes_and_jump_boundaries() {
    let mut b = vec![0; 64];
    u32_at(&mut b, 36, 1);
    u32_at(&mut b, 40, 60);
    b.extend_from_slice(&[0, 0, 5, 0x80, 0x80, 0x80, 0x80, 0x78, 0]);
    let lnp = b.len() as u32;
    u32_at(&mut b, 60, lnp);
    b.extend_from_slice(&[2, 12, 0]);
    let browser = AbcBrowser::parse(finish(b)).unwrap();
    let info = browser.debug_info(64).unwrap();
    assert_eq!(info.constants, vec![0x80000000]);
    let state = browser.line_number_program(&info).unwrap();
    assert_eq!(state.events[0].line, i64::from(i32::MIN) - 4);
    let f = fixture();
    let mut b = f.bytes;
    b[f.code as usize + 4..f.code as usize + 6].copy_from_slice(&[77, 0]);
    let browser = AbcBrowser::parse(b.clone()).unwrap();
    let isa = Isa::load().unwrap();
    assert_eq!(
        browser.disassemble(f.method, &isa).unwrap()[0].tokens[1].jump_target,
        Some(0)
    );
    b[f.code as usize + 5] = 1;
    assert!(
        AbcBrowser::parse(b)
            .unwrap()
            .disassemble(f.method, &isa)
            .is_err()
    );
}
#[test]
fn resource_literals_and_unicode_token_ranges() {
    let mut b = vec![0; 60];
    let mut keys = Vec::new();
    for key in ["id", "type", "params", "bundleName", "moduleName"] {
        keys.push(string(&mut b, key));
    }
    let bundle = string(&mut b, "bundle");
    let module = string(&mut b, "entry");
    let offset = b.len() as u32;
    word(&mut b, 20);
    for (i, key) in keys.into_iter().enumerate() {
        b.push(5);
        word(&mut b, key);
        match i {
            0 => {
                b.push(2);
                word(&mut b, 0x01000004);
            }
            1 => {
                b.push(2);
                word(&mut b, 9);
            }
            2 => b.extend_from_slice(&[0xff, 0]),
            _ => {
                b.push(5);
                word(&mut b, if i == 3 { bundle } else { module });
            }
        }
    }
    let browser = AbcBrowser::parse(finish(b)).unwrap();
    assert_eq!(
        browser
            .resource_id(&browser.literal_array(offset).unwrap())
            .unwrap(),
        Some(0x01000004)
    );
    let instruction = Isa::load().unwrap().decode(&[68, 0x21]).unwrap().remove(0);
    let mut rows = vec![DisassemblyRow {
        instruction,
        text: String::new(),
        tokens: vec![DisplayToken {
            byte_start: 0,
            byte_end: 0,
            kind: "literal".into(),
            text: "literal".into(),
            reference: None,
            jump_target: None,
            resource_id: Some(0x01000004),
            hover: None,
        }],
        source_range: ByteRange { start: 0, end: 2 },
        raw_hex: "4421".into(),
        line: None,
        column: None,
    }];
    decorate_resources(&mut rows, |id| {
        Ok(Some(ResourceLabel {
            id,
            name: "app.string.名字".into(),
            description: Some("中文".into()),
        }))
    })
    .unwrap();
    assert_eq!(rows[0].text, "$r(\"app.string.名字\")");
    let token = &rows[0].tokens[0];
    assert_eq!(&rows[0].text[token.byte_start..token.byte_end], token.text);
}

#[test]
fn literal_scalar_tags_and_typed_array_widths_preserve_raw_payloads() {
    for tag in [
        0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0xff,
    ] {
        let mut b = vec![0; 60];
        let target = string(&mut b, "target");
        let offset = b.len() as u32;
        word(&mut b, 2);
        b.push(tag);
        match tag {
            0 | 1 | 8 | 0x19 | 0xff => b.push(1),
            9 => b.extend_from_slice(&321u16.to_le_bytes()),
            4 => b.extend_from_slice(&0x7ff8000000000001u64.to_le_bytes()),
            2 | 3 | 0x17 => word(&mut b, 0x87654321),
            _ => word(&mut b, target),
        }
        let end = b.len() as u32;
        let browser = AbcBrowser::parse(finish(b)).unwrap();
        let literal = browser.literal_array(offset).unwrap();
        assert_eq!(literal.range.end, end);
        assert_eq!(literal.values[0].tag, tag);
        if tag == 3 {
            assert!(matches!(
                literal.values[0].value,
                LiteralValue::Float { bits: 0x87654321 }
            ));
        }
        if tag == 4 {
            assert!(matches!(
                literal.values[0].value,
                LiteralValue::Double {
                    bits: 0x7ff8000000000001
                }
            ));
        }
    }
    for tag in 0x0au8..=0x15 {
        let mut b = vec![0; 60];
        let target = string(&mut b, "element");
        let offset = b.len() as u32;
        word(&mut b, 1);
        b.push(tag);
        word(&mut b, 1);
        let width = match tag {
            0x0a..=0x0c => 1,
            0x0d..=0x0e => 2,
            0x11 | 0x12 | 0x14 => 8,
            _ => 4,
        };
        let raw = if tag == 0x15 { u64::from(target) } else { 1 };
        b.extend_from_slice(&raw.to_le_bytes()[..width]);
        let browser = AbcBrowser::parse(finish(b)).unwrap();
        let array = browser.literal_array(offset).unwrap();
        let values = browser.typed_array_values(&array.values[0], 0, 1).unwrap();
        assert_eq!(values[0].raw_bits, raw);
        assert_eq!(values[0].string.is_some(), tag == 0x15);
    }
    let mut b = vec![0; 60];
    word(&mut b, 2);
    b.push(0x1d);
    b.push(0);
    assert!(
        AbcBrowser::parse(finish(b))
            .unwrap()
            .literal_array(60)
            .is_err()
    );
}

#[test]
fn every_isa_jump_encoding_exposes_a_checked_target() {
    let isa = Isa::load().unwrap();
    for description in instruction_descriptions()
        .unwrap()
        .into_iter()
        .filter(|d| d.name.starts_with('j'))
    {
        let f = fixture();
        let mut b = f.bytes;
        let original = AbcBrowser::parse(b.clone()).unwrap();
        let tag = original
            .method(f.method)
            .unwrap()
            .tags
            .into_iter()
            .find(|tag| tag.id == 1)
            .unwrap();
        let code = b.len() as u32;
        b.extend_from_slice(&[1, 3]);
        uleb(&mut b, description.width_bytes);
        b.push(0);
        let mut encoding = vec![0; description.width_bytes as usize];
        if let Some(prefix) = description.prefix {
            encoding[0] = prefix;
            encoding[1] = description.opcode;
        } else {
            encoding[0] = description.opcode;
        }
        b.extend_from_slice(&encoding);
        u32_at(&mut b, tag.range.start as usize + 1, code);
        let browser = AbcBrowser::parse(finish(b)).unwrap();
        let rows = browser.disassemble(f.method, &isa).unwrap();
        assert!(
            rows[0]
                .tokens
                .iter()
                .any(|token| token.jump_target == Some(0)),
            "{} {}",
            description.name,
            description.format
        );
    }
}
