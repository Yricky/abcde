use abcde::{
    abc::Abc,
    analysis::Index,
    isa::{Isa, OperandKind},
    module::{self, ModuleFormat},
};
use std::process::Command;

const O2: &[u8] = include_bytes!("fixtures/constructor-deferred/o2.abc");
const RECORD: &str = "&constructor_deferred&1";

#[test]
fn an_arrow_passed_to_super_reads_the_receiver_only_when_called() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/constructor-deferred/o0.abc").as_slice(),
        O2,
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, RECORD, &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        let constructor = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#Register"))
            .unwrap();
        let arrow = m
            .lowered
            .closures
            .iter()
            .find(|c| c.parent_method == constructor.offset)
            .unwrap();
        assert!(arrow.environments.iter().any(|e| e.0 == constructor.offset));
        assert_eq!(arrow.function_kind, 2);
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let js = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
async function run(src){
    const error={},replacement={},value={};
    let saved, nested, mode='check', first;
    globalThis.Parent=class {
        constructor(callback){
            saved=callback;
            if(mode==='throw')throw error;
            if(mode==='read')return callback();
            if(mode==='ordinary'){first=callback();return}
            if(mode==='both')assert.equal(callback(false),value);
            if(mode==='defer'){
                nested=callback();
                assert.throws(()=>nested(), ReferenceError);
            }else assert.throws(()=>callback.call({value:9},true), ReferenceError);
            if(mode==='replace')return replacement;
        }
    };
    const m=new vm.SourceTextModule(src);
    await m.link(()=>assert.fail());await m.evaluate();
    const {Register,Both,Defer,Ordinary}=m.namespace;
    const a=new Register(value),read=saved;
    assert.equal(read.call(null),value);
    mode='replace';assert.equal(new Register(2),replacement);
    assert.equal(saved(),2);a.value=3;assert.equal(read(),3);
    mode='read';assert.throws(()=>new Register(5),ReferenceError);
    mode='throw';assert.throws(()=>new Register(6),e=>e===error);
    assert.throws(()=>saved(),ReferenceError);
    mode='both';new Both(value);assert.equal(saved(true),value);
    mode='defer';new Defer(value);assert.equal(nested(),value);
    mode='ordinary';const b=new Ordinary(value);
    assert.equal(first,value);assert.equal(b.later.call(null),value);
}
(async()=>{await run($ORIG);await run($SRC)})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&src).unwrap())
            .replace(
                "$ORIG",
                &serde_json::to_string(include_str!("fixtures/constructor-deferred/source.js"))
                    .unwrap(),
            );
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &js])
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
fn an_early_arrow_needs_a_guarded_immutable_receiver_and_a_proven_super_argument() {
    let isa = Isa::load().unwrap();
    for (child, pc) in [(false, 0xe), (false, 0x1f), (true, 0x4), (true, 0x2)] {
        let mut abc = Abc::parse(O2.to_vec()).unwrap();
        let ctor = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#Register"))
            .unwrap();
        let code = ctor.code.as_ref().unwrap().decode(&isa).unwrap();
        let id = if child {
            let def = code.iter().find(|i| i.name == "definefunc").unwrap();
            let id = def
                .operands
                .iter()
                .find(|o| o.kind == OperandKind::MethodId)
                .unwrap();
            abc.resolve_id(ctor, id.value as u32).unwrap()
        } else {
            ctor.offset
        };
        let code = abc
            .methods
            .iter_mut()
            .find(|m| m.offset == id)
            .unwrap()
            .code
            .as_mut()
            .unwrap();
        let mut bytes = code.bytes.read().unwrap();
        match pc {
            0xe => bytes[0xf] = 0x72, // pass a parameter instead of the closure
            0x1f => bytes[0x1f..0x21].fill(213), // lose the slot publication
            4 => bytes[4..7].fill(213), // remove receiver guard
            2 => bytes[2..4].copy_from_slice(&[0x3d, 0]), // write outer receiver
            _ => unreachable!(),
        }
        code.bytes = bytes.into();
        let error = module::recover_module(&abc, RECORD, &isa)
            .err()
            .unwrap_or_else(|| panic!("accepted {pc:x}"));
        assert!(
            format!("{error:#}").contains("unsupported_super_protocol"),
            "{error:#}"
        );
    }
}
