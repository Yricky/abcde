use abcde::{
    abc::Abc,
    analysis::{BindingKind, Index},
    commonjs::{self, PARAMETERS},
    context::ContextIndex,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const ENTRY: &str = "&legacy&1";
const O0: &[u8] = include_bytes!("fixtures/commonjs/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/commonjs/o2.abc");

#[test]
fn loader_parameters_and_lexical_slots_keep_distinct_owners_in_both_views() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        assert!(abc.is_commonjs(ENTRY).unwrap());
        assert!(!abc.is_esm_request(ENTRY).unwrap());
        assert!(abc.module_record(ENTRY).unwrap().is_none());
        let entry = abc.module_entry(ENTRY).unwrap();
        let proof = commonjs::verify(&abc, ENTRY, &isa).unwrap();
        assert_ne!(proof.body_method, entry.offset);
        assert_eq!(proof.initializer, entry.offset);
        assert_eq!(proof.parameters, PARAMETERS);
        assert_eq!(proof.receiver, "exports");
        let contexts = ContextIndex::build(&abc, &isa).unwrap();
        let record = contexts.records.iter().find(|r| r.record == ENTRY).unwrap();
        assert!(record.verified_root && record.metadata.is_none());
        assert_eq!(
            record.commonjs.as_ref().unwrap().body_method,
            proof.body_method
        );
        let root = contexts
            .contexts
            .iter()
            .find(|c| c.method == entry.offset)
            .unwrap();
        assert_eq!(root.role, "commonjs_entry");
        assert!(
            contexts
                .contexts
                .iter()
                .any(|c| c.method == proof.body_method
                    && c.parent_context.as_ref() == Some(&root.id))
        );
        let m = module::recover_module(&abc, ENTRY, &isa).unwrap();
        assert!(m.lowered.imports.is_empty());
        assert_eq!(m.lowered.function.params, PARAMETERS);
        assert_eq!(m.archive_format(), ModuleFormat::CommonJs);
        let index = Index::module(&m).unwrap();
        index.values().unwrap().call_origins().unwrap();
        assert_eq!(
            index
                .bindings
                .iter()
                .filter(|b| b.function.0 == 0 && b.kind == BindingKind::Parameter)
                .map(|b| b.name)
                .collect::<Vec<_>>(),
            PARAMETERS
        );
        assert!(index.references.iter().any(|r| {
            r.name == "arg0"
                && r.binding
                    .is_some_and(|b| index.bindings[b.0].function.0 != 0)
        }));
        assert!(
            index
                .statements
                .iter()
                .filter(|s| s.function.0 == 0)
                .all(|s| s.owner_method == Some(proof.body_method))
        );
        let report = serde_json::to_value(&m.metadata).unwrap();
        assert!(report.get("offset").is_none());
        assert_eq!(report["commonjs"]["initializer"], entry.offset);
        for dialect in [ModuleFormat::EcmaScript, ModuleFormat::ArkTs] {
            assert!(module::decompile_with_format(&abc, ENTRY, &isa, dialect).is_err());
            assert!(m.emit(dialect).is_err());
            assert!(m.simplified_source(dialect).is_err());
        }
        let compiled =
            module::decompile_with_format(&abc, ENTRY, &isa, ModuleFormat::CommonJs).unwrap();
        let simplified = compiled.simplified_source().unwrap();
        assert_eq!(m.emit(m.archive_format()).unwrap(), compiled.source);
        assert_eq!(m.simplified_source(m.archive_format()).unwrap(), simplified);
        assert_ne!(compiled.source, simplified);
        for source in [&compiled.source, &simplified] {
            assert!(source.starts_with("\"use strict\";"));
            assert!(source.contains("require"));
            assert!(!source.contains("import ") && !source.contains("export "));
            let script=r#"
const assert = require('node:assert/strict'), vm = require('node:vm');
const run = vm.compileFunction($SOURCE, ['exports','require','module','__filename','__dirname']);
for (const stop of [false,true]) {
    const helper = {stop,value:{}}, initial={}, mod={exports:initial};
    let calls=0;
    function load(id){'use strict';assert.equal(this,undefined);assert.equal(id,'helper');calls++;return helper}
    run.call(initial,initial,load,mod,'entry.js','folder');
    assert.equal(calls,1);
    assert.equal(initial.initial,initial);
    assert.equal(initial.argumentsMatch,true);
    const args=initial.loader.call(mod,19);
    assert.deepEqual(args,[19,mod,helper,initial,mod,'entry.js','folder']);
    if(stop) assert.equal(mod.exports,initial);
    else {
        assert.notEqual(mod.exports,initial);
        assert.equal(mod.exports.result,helper.value);
        assert.equal(mod.exports.original,initial);
    }
}
"#.replace("$SOURCE",&serde_json::to_string(source).unwrap());
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}\n{source}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn corrupt_loader_metadata_or_effects_cannot_seed_the_index_or_emit_source() {
    let isa = Isa::load().unwrap();
    for change in 0..12 {
        let mut bytes = O2.to_vec();
        if change == 0 {
            let at = bytes.windows(7).position(|s| s == b"Reflect").unwrap();
            bytes[at] = b'X';
        }
        let mut abc = Abc::parse(bytes).unwrap();
        let proof = commonjs::verify(&abc, ENTRY, &isa).ok();
        if let Some(p) = proof {
            let entry = abc
                .methods
                .iter_mut()
                .find(|m| m.offset == p.initializer)
                .unwrap();
            let code = entry.code.as_mut().unwrap();
            let mut bytes = code.bytes.read().unwrap();
            let instructions = code.decode(&isa).unwrap();
            let array_write = instructions
                .iter()
                .find(|i| i.name == "stownbyindex")
                .unwrap()
                .offset as usize;
            let call = p.call_pc as usize;
            match change {
                1 => bytes[call + 4] += 1,                             // thisValue
                2 => bytes[call + 2] += 1,                             // Reflect receiver
                3 => bytes[call + 3] += 1,                             // function to invoke
                4 => bytes[call + 5] -= 1,                             // argument list
                5 => bytes[array_write - 1] += 1, // wrong parameter in first element
                6 => bytes[array_write + 3] += 1, // array index
                7 => bytes[p.definition_pc as usize + 4] = 4, // arity
                8 => bytes.push(101),             // extra return
                9 => bytes.splice(call..call, [41, 0]).for_each(drop), // extra observable call
                10 => code.num_args = 7,
                11 => bytes[5] = 4, // overwrite an argument
                _ => panic!("malformed global name was accepted"),
            }
            code.bytes = bytes.into();
        } else {
            assert_eq!(change, 0);
        }
        assert!(commonjs::verify(&abc, ENTRY, &isa).is_err(), "{change}");
        assert!(
            module::recover_module(&abc, ENTRY, &isa).is_err(),
            "{change}"
        );
        assert!(
            ContextIndex::build(&abc, &isa).unwrap().contexts.is_empty(),
            "{change}"
        );
    }
}
