//! Native block lifetime, deferred reads and exceptional cleanup in a for-of.
use abcde::{
    abc::Abc,
    analysis::Index,
    context::ContextIndex,
    ir::Stmt,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iteration-capture/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iteration-capture/o2.abc");

#[test]
fn each_iteration_owns_its_bindings_in_both_source_views() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let recovered = module::recover_module(&abc, "&iteration_capture&1", &isa).unwrap();
        let index = Index::module(&recovered).unwrap();
        index.dataflow().unwrap();
        let mut slots = 0;
        for b in &index.bindings {
            if b.name.starts_with("__abc_lex_") {
                slots += 1;
                assert!(b.captured, "{}", b.name);
                let declaration = &index.statements[b.declaration.unwrap().0];
                assert_eq!(declaration.offsets.len(), 1);
                let owner = abc.method(declaration.owner_method.unwrap()).unwrap();
                let code = owner.code.as_ref().unwrap().decode(&isa).unwrap();
                assert!(
                    code.iter()
                        .any(|i| i.offset == declaration.offsets[0] && i.name == "newlexenv")
                );
                assert!(index.statements.iter().any(|s| matches!(&s.node.kind,
                    Stmt::ForOf {body,..} if body.iter().any(|d| std::ptr::eq(d, declaration.node)))));
            }
        }
        assert_eq!(slots, 6); // Five captured variables and one readiness flag.
        for src in [
            recovered.emit(ModuleFormat::EcmaScript).unwrap(),
            recovered
                .simplified_source(ModuleFormat::EcmaScript)
                .unwrap(),
        ] {
            let script = r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
async function run(src) {
    const mod=new vm.SourceTextModule(src);
    await mod.link(()=>assert.fail());await mod.evaluate();
    const {snapshot,counter,nested,deferred}=mod.namespace;
    const a={}, b={};
    assert.deepEqual(snapshot([]),[]);
    assert.deepEqual(snapshot([1,3,1,undefined]),[1,3,1,undefined]);
    const [first,second]=snapshot([a,b]);
    assert.equal(first,a);assert.equal(second,b);
    const [[incA,readA],[incB,readB]]=counter([3,7]);
    assert.deepEqual([readA(),incA(),incA(),readB(),incB(),readA(),readB()],[3,4,5,7,8,5,8]);
    const rows=[[11,12],[],[21,22]];
    const callbacks=nested(rows);
    rows[0][0]=100;
    assert.deepEqual(callbacks.map(fn=>fn()),[[100,11],[100,12],[21,21],[21,22]]);
    const reads=[];
    deferred([undefined,2,5],read=>{
        assert.throws(read,ReferenceError);
        reads.push(read);
    });
    assert.deepEqual(reads.map(fn=>fn()),[undefined,2,5]);
    const marker={}, events=[], pending=[];
    function* items(){try{yield 7; yield 8;}finally{events.push('close');throw {}}}
    assert.throws(()=>deferred(items(),read=>{
        pending.push(read);
        if (pending.length===2) throw marker;
    }),e=>e===marker);
    assert.deepEqual(events,['close']);
    assert.equal(pending[0](),7);
    assert.throws(pending[1],ReferenceError);
}
(async()=>{await run($ORIGINAL);await run($SOURCE)})().catch(e=>{console.error(e);process.exitCode=1});
"#
                .replace("$ORIGINAL", &serde_json::to_string(include_str!("fixtures/iteration-capture/source.js")).unwrap())
                .replace("$SOURCE", &serde_json::to_string(&src).unwrap());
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
fn context_templates_describe_each_enclosing_iterator() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let index = ContextIndex::build(&abc, &isa).unwrap();
        let mut depths = vec![];
        for c in &index.contexts {
            let frames = c.capture.facts();
            if frames.is_empty() {
                continue;
            }
            let template = index.lower_template(&abc, &isa, &c.id).unwrap();
            Index::template(&template).unwrap().dataflow().unwrap();
            for frame in &frames {
                let owner = abc.method(frame.owner_method).unwrap();
                let code = owner.code.as_ref().unwrap().decode(&isa).unwrap();
                assert!(code.iter().any(|i| i.offset == frame.iteration_pc.unwrap() && i.name=="getiterator"));
                assert!(
                    template
                        .required_lexical
                        .iter()
                        .any(|s| s.owner_method == frame.owner_method
                            && s.environment_offset == frame.allocation_pc)
                );
            }
            depths.push(frames.len());
        }
        depths.sort_unstable();
        assert_eq!(depths, [1, 1, 1, 1, 2], "{:?}", index.diagnostics);
    }
}

#[test]
fn a_missing_pop_or_reentered_allocation_is_not_an_iteration_scope() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#snapshot"))
        .unwrap();
    let code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    for pc in [0x5a, 0x5f] {
        let mut bad = code.clone();
        let pop = bad.iter_mut().find(|i| i.offset == pc).unwrap();
        assert_eq!(pop.name, "poplexenv");
        pop.name = "nop".into();
        assert!(abcde::decompile_decoded(&abc, m, &bad).is_err());
    }
    let mut bad = code;
    let back = bad.iter_mut().find(|i| i.offset == 0x60).unwrap();
    assert_eq!(back.name, "jmp");
    back.operands.last_mut().unwrap().value = 0x3b - 0x60;
    assert!(abcde::decompile_decoded(&abc, m, &bad).is_err());
}

#[test]
fn a_dead_iterable_cleanup_cannot_hide_a_live_or_modified_handler() {
    let abc = Abc::parse(O0.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#snapshot"))
        .unwrap();
    let code = m.code.as_ref().unwrap().decode(&isa).unwrap();
    let mut bad = code.clone();
    let pop = bad.iter_mut().find(|i| i.offset == 0x1a).unwrap();
    assert_eq!(pop.name, "poplexenv");
    pop.name = "ldhole".into();
    assert!(abcde::decompile_decoded(&abc, m, &bad).is_err());

    // The normal path must skip the whole handler, including the pop.
    let mut bad = code;
    let jump = bad.iter_mut().find(|i| i.offset == 0x16).unwrap();
    assert_eq!(jump.name, "jmp");
    jump.operands.last_mut().unwrap().value = 0x1a - 0x16;
    assert!(abcde::decompile_decoded(&abc, m, &bad).is_err());
}
