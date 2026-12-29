use abcde::abc::Abc;
use std::collections::BTreeSet;

const O0: &[u8] = include_bytes!("fixtures/concurrent/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/concurrent/o2.abc");

#[test]
fn concurrent_imports_distinguish_an_empty_dependency_set_from_no_annotation() {
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let mut seen = 0;
        for method in &abc.methods {
            let requests = abc.concurrent_requests(method).unwrap();
            if method.function_kind() != 7 {
                assert!(requests.is_none());
                continue;
            }
            seen += 1;
            let expected = if method.name.ends_with("#ignore") {
                BTreeSet::new()
            } else if method.name.ends_with("#nested") {
                BTreeSet::from([0])
            } else {
                BTreeSet::from([0, 1])
            };
            assert_eq!(requests, Some(expected));
        }
        assert_eq!(seen, 4);
    }
}

#[test]
fn malformed_annotation_key_tag_count_and_duplicate_are_rejected() {
    let mut abc = Abc::parse(O2.to_vec()).unwrap();
    let job = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#run"))
        .unwrap();
    let pc = *job
        .annotations
        .iter()
        .find(|&&pc| O2[pc as usize + 2..][..2] == [3, 0])
        .unwrap();
    job.annotations.push(pc);
    assert!(
        abc.concurrent_requests(
            abc.methods
                .iter()
                .find(|m| m.name.ends_with("#run"))
                .unwrap()
        )
        .is_err()
    );
    let pc = pc as usize;
    for (at, len) in [(pc + 2, 2), (pc + 4, 4), (pc + 4 + 8 * 3, 1)] {
        let mut invalid = O2.to_vec();
        invalid[at..at + len].fill(0xff);
        let abc = Abc::parse(invalid).unwrap();
        let job = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#run"))
            .unwrap();
        assert!(abc.concurrent_requests(job).is_err());
    }
}

use abcde::{
    analysis::Index,
    context::ContextIndex,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const RECORD: &str = "&concurrent&1";

#[test]
fn concurrent_result_protocol_survives_both_views_and_context_selection() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, RECORD, &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.dataflow().unwrap();
        index.values().unwrap().call_origins().unwrap();
        let origins = &m.lowered.concurrent_origins;
        assert_eq!(origins.len(), 4);
        assert_eq!(origins.iter().filter(|o| o.asynchronous).count(), 1);
        assert_eq!(
            origins
                .iter()
                .map(|o| o.notify_offsets.len())
                .sum::<usize>(),
            // O0 keeps an unreachable implicit async return.
            if bytes == O0 { 8 } else { 7 }
        );
        let contexts = ContextIndex::build(&abc, &isa).unwrap();
        for origin in origins {
            let method = abc.method(origin.owner_method).unwrap();
            let raw = method.code.as_ref().unwrap().decode(&isa).unwrap();
            assert_eq!(
                origin.notify_offsets,
                raw.iter()
                    .filter(|op| op.name == "callruntime.notifyconcurrentresult")
                    .map(|op| op.offset)
                    .collect::<Vec<_>>()
            );
            let ctx = contexts
                .contexts
                .iter()
                .find(|c| c.method == origin.owner_method)
                .unwrap();
            let template = contexts.lower_template(&abc, &isa, &ctx.id).unwrap();
            Index::template(&template).unwrap().dataflow().unwrap();
            assert!(template.lowered.function.flavor.is_concurrent());
            assert_eq!(
                template.lowered.function.flavor.is_async(),
                origin.asynchronous
            );
            assert!(template.lowered.emit_method().is_err());
            assert!(abcde::decompile(&abc, method, &isa).is_err());
        }
        assert!(m.emit(ModuleFormat::EcmaScript).is_err());
        assert!(m.simplified_source(ModuleFormat::EcmaScript).is_err());
        assert!(module::decompile(&abc, RECORD, &isa).is_err());
        for src in [
            m.emit(ModuleFormat::ArkTs).unwrap(),
            m.simplified_source(ModuleFormat::ArkTs).unwrap(),
        ] {
            assert_eq!(
                src.lines()
                    .filter(|l| l.trim() == r#""use concurrent";"#)
                    .count(),
                4
            );
            // Node validates only JS-level call, exception and promise semantics.
            let script = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
(async()=>{
    const module=new vm.SourceTextModule($SRC),cause={},second={},seen=[];
    const tools=new vm.SyntheticModule(['map'],function(){
        this.setExport('map',v=>{seen.push(v);if (v===second)throw second;return v===cause?42:v+1});
    });
    const gates=new vm.SyntheticModule(['check'],function(){
        this.setExport('check',x=>x===cause?Promise.reject(cause):x);
    });
    await module.link(id=>id==='tools'?tools:gates);await module.evaluate();
    const {run,ignore,task,nested}=module.namespace;
    assert.equal(run(false),false);assert.equal(run(5),6);
    assert.throws(()=>run(second),e=>e===second);
    let n=0;assert.equal(ignore(()=>n++),undefined);assert.equal(n,1);
    assert.equal(nested(f=>f()),2);
    assert.equal(await task(7),8);assert.equal(await task(cause),42);
    await assert.rejects(task(second),e=>e===second);
    assert.deepEqual(seen,[5,second,1,7,cause,second,second]);
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&src).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &script])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{src}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn notification_must_be_terminal_use_the_same_value_and_dominate_return() {
    let isa = Isa::load().unwrap();
    for (method, pc, value) in [
        ("#run", 0x20, 4),           // different result after notify
        ("#run", 0x1a, 0x21 - 0x19), // jump over notify
        ("#run", 0x1a, 0x1d - 0x19), // bypass reload proof
        ("#run", 0x1d, 0xd5),        // missing notification
        ("#ignore", 4, 1),           // implicit return not undefined
        ("#task", 0x41, 2),          // wrong resolve reload
        ("#task", 0x66, 1),          // wrong reject reload
    ] {
        let mut abc = Abc::parse(O2.to_vec()).unwrap();
        let m = abc
            .methods
            .iter_mut()
            .find(|m| m.name.ends_with(method))
            .unwrap();
        let code = m.code.as_mut().unwrap();
        let mut bytes = code.bytes.read().unwrap();
        bytes[pc] = value;
        if pc == 0x1d {
            bytes[pc + 1] = value
        }
        code.bytes = bytes.into();
        let err = module::recover_module(&abc, RECORD, &isa)
            .err()
            .expect("accepted mutation");
        assert!(
            format!("{err:#}").contains("unsupported_concurrent_protocol"),
            "{method} {pc:x}: {err:#}"
        );
    }
}

#[test]
fn a_matching_request_count_cannot_substitute_another_dependency() {
    let mut bytes = O2.to_vec();
    let abc = Abc::parse(bytes.clone()).unwrap();
    let nested = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#nested"))
        .unwrap();
    // The nested arrow reads request 0. Request 1 also exists and is
    // used by a sibling, but not by this concurrent function.
    let offset = nested
        .annotations
        .iter()
        .map(|&pc| pc as usize)
        .find(|&pc| {
            bytes[pc + 2..pc + 4] == [1, 0]
                && bytes[pc + 12] == b'7'
                && abc
                    .string(u32::from_le_bytes(
                        bytes[pc + 4..pc + 8].try_into().unwrap(),
                    ))
                    .is_ok_and(|name| name == "ConcurrentModuleRequest")
        })
        .unwrap();
    bytes[offset + 8..offset + 12].copy_from_slice(&1u32.to_le_bytes());
    let abc = Abc::parse(bytes).unwrap();
    let err = module::recover_module(&abc, RECORD, &Isa::load().unwrap())
        .err()
        .expect("wrong request accepted");
    assert!(
        format!("{err:#}").contains("unsupported_concurrent_requests"),
        "{err:#}"
    );
}
