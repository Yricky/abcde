//! The counting update runs on next iteration's storage. Even callbacks
//! invoked during numeric coercion must still see the previous binding.
use abcde::{
    abc::Abc,
    analysis::Index,
    context::ContextIndex,
    ir::Stmt,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;
const O0: &[u8] = include_bytes!("fixtures/counted-capture/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/counted-capture/o2.abc");

#[test]
fn condition_body_and_increment_retain_the_right_environment() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&counted_capture&1", &isa).unwrap();
        let idx = Index::module(&m).unwrap();
        idx.dataflow().unwrap();
        let mut count = 0;
        for b in idx
            .bindings
            .iter()
            .filter(|b| b.captured && b.name.starts_with("__abc_lex_"))
        {
            count += 1;
            let stmt = &idx.statements[b.declaration.unwrap().0];
            assert_eq!(stmt.offsets.len(), 2);
            let owner = abc.method(stmt.owner_method.unwrap()).unwrap();
            let code = owner.code.as_ref().unwrap().decode(&isa).unwrap();
            assert!(stmt.offsets.iter().all(|pc| {
                code.iter()
                    .any(|i| i.offset == *pc && i.name == "newlexenv")
            }));
            assert!(
                idx.statements
                    .iter()
                    .any(|s| matches!(&s.node.kind,Stmt::While{body,..} if
                body.iter().any(|d|std::ptr::eq(d,stmt.node))))
            );
        }
        assert_eq!(count, 6);
        assert!(
            idx.references
                .iter()
                .filter(|r| r.name.starts_with("__abc_lex_"))
                .all(|r| r.binding.is_some())
        );
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script=r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function run(src){
    const mod=new vm.SourceTextModule(src);
    await mod.link(()=>assert.fail());await mod.evaluate();
    const {indices,values,both,filter,until}=mod.namespace;
    for(const n of [0,1,2,7]){
        const reads=indices(n);
        assert.deepEqual(reads.map(fn=>fn()),Array.from({length:n},(_,i)=>i));
    }
    const item={};
    const a=[undefined,0,item,3,4];
    const reads=values(a);
    assert.deepEqual(reads.map(fn=>fn()),a);
    assert.equal(reads[2](),item);
    assert.deepEqual(filter(a).map(fn=>fn()),[item,3,4]);
    const saved=[];
    both(['A','B','C','D'],(get,set)=>{
        if(saved.length>5)throw Error('nonterminating');
        saved.push([get,set]);
        if(saved.length===1)set(1);
    });
    assert.deepEqual(saved.map(([get])=>get()),[[1,'A'],[2,'C'],[3,'D']]);
    saved[1][1](20);assert.deepEqual(saved.map(([get])=>get()),[[1,'A'],[20,'C'],[3,'D']]);
    const live=[];
    both([10,11,12],(get,set)=>{
        if(live.length>4)throw Error('nonterminating');
        if(!live.length){
            const obj={valueOf(){assert.equal(get()[0],obj);set(99);return 1}};
            set(obj);
        }
        live.push(get);
    });
    assert.deepEqual(live.map(fn=>fn()),[[99,10],[2,12]]);
    const retained=[];
    const last=until(5,get=>{retained.push(get);return get()===2});
    assert.equal(last,retained[2]);assert.deepEqual(retained.map(get=>get()),[0,1,2]);
    assert.equal(until(0,()=>assert.fail()),null);
    const marker={};let old;
    assert.throws(()=>until(2,get=>{old=get;throw marker}),e=>e===marker);
    assert.equal(old(),0);
}
(async()=>{await run($ORIGINAL);await run($SOURCE)})().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/counted-capture/source.js")).unwrap())
   .replace("$SOURCE",&serde_json::to_string(&source).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &script])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{source}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn context_capture_has_one_logical_owner_and_the_loop_header() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let index = ContextIndex::build(&abc, &isa).unwrap();
        let mut count = 0;
        for c in &index.contexts {
            let facts = c.capture.facts();
            if facts.is_empty() {
                continue;
            }
            count += 1;
            assert_eq!(facts.len(), 1);
            let f = &facts[0];
            let head = f.iteration_pc.unwrap();
            let m = abc.method(f.owner_method).unwrap();
            let code = m.code.as_ref().unwrap().decode(&isa).unwrap();
            assert!(code.iter().any(|i| i.name == "jmp"
                && abcde::cfg::jump_target(i).unwrap() == head
                && i.offset > head));
            let t = index.lower_template(&abc, &isa, &c.id).unwrap();
            assert!(t.required_lexical.iter().all(
                |s| s.environment_offset == f.allocation_pc && s.owner_method == f.owner_method
            ));
        }
        assert_eq!(count, 6, "{:?}", index.diagnostics);
    }
}

#[test]
fn damaged_copies_missing_initialization_and_wrong_backedges_fail_closed() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    for (name, pc, operand, value) in [
        ("both", 0x49, 0, 1),             // different frame sizes
        ("both", 0x4f, 0, 1),             // restore both slots from the same temporary
        ("both", 0x51, 1, 0),             // overwrite the first slot on restore
        ("both", 0x6b, 0, 0x2c - 0x6b),   // test bypass
        ("filter", 0x2a, 0, 0x3b - 0x2a), // reaches closure without writing value
        ("filter", 0x2a, 0, 0x4f - 0x2a), // branches into the restore
    ] {
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(&format!("#{name}")))
            .unwrap();
        let mut code = m.code.as_ref().unwrap().decode(&isa).unwrap();
        code.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, m, &code).is_err(),
            "accepted {pc:x}"
        );
    }
}
