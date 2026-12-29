//! Shared inheritance keeps the original guarded base and reuses the derived
//! receiver proof. Node exercises only the public fixture's JS projection.
use abcde::{
    abc::Abc,
    analysis::{CallKind, Index},
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const RECORD: &str = "&sendable_derived&1";
const O0: &[u8] = include_bytes!("fixtures/sendable-derived/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/sendable-derived/o2.abc");

#[test]
fn shared_bases_preserve_import_phase_super_calls_and_receiver_identity() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, RECORD, &isa).unwrap();
        let index = Index::module(&m).unwrap();
        index.values().unwrap();
        assert_eq!(m.lowered.classes.len(), 2);
        for c in &m.lowered.classes {
            let shared = c.sendable.as_ref().unwrap();
            assert!(c.derived);
            let pc = shared.base_read_offset.unwrap();
            let origin = m
                .lowered
                .import_origins
                .iter()
                .find(|i| i.instruction_offset == pc && i.owner_method == c.parent_method)
                .unwrap();
            assert_eq!(
                origin.import.imported.as_deref(),
                Some(if c.name == "Child" { "Base" } else { "Another" })
            );
            assert_eq!(
                origin.import.phase == abcde::metadata::RequestPhase::Lazy,
                c.name == "Forward"
            );
            let call = index
                .calls
                .iter()
                .find(|site| {
                    site.invocation.is_some_and(|op| {
                        op.method == c.constructor && op.opcode.starts_with("supercall")
                    })
                })
                .unwrap();
            assert_eq!(call.kind, CallKind::Construct);
            assert_eq!(call.arguments_array.is_some(), c.name == "Forward");
            assert_eq!(call.argument_count(), (c.name == "Child").then_some(1));
            assert_eq!(
                index
                    .values()
                    .unwrap()
                    .trace(call.expression)
                    .unwrap()
                    .origins[0]
                    .root,
                abcde::analysis::values::Root::Constructed
            );
        }
        assert!(m.emit(ModuleFormat::EcmaScript).is_err());
        for source in [
            m.emit(ModuleFormat::ArkTs).unwrap(),
            m.simplified_source(ModuleFormat::ArkTs).unwrap(),
        ] {
            assert_eq!(source.matches("use sendable").count(), 2);
            assert_eq!(source.matches(" extends ").count(), 2);
            assert!(source.contains("import lazy") && source.contains("super(..."));
            let source = source
                .replace("import lazy ", "import ")
                .replace("count: number;", "count;");
            let js = r#"
const vm=require("node:vm"),assert=require("node:assert/strict");
(async()=>{
 const sentinel={},replacement={};
 const Parent=class {
   constructor(...args) {
     if (args[0]==="fail") throw sentinel;
     if (args[0]==="replace") return replacement;
     this.target=new.target; this.args=args;
   }
 };
 const m=new vm.SourceTextModule($SRC);
 await m.link(id=>{
   const symbol=id==="./base"?"Base":"Another";
   return new vm.SyntheticModule([symbol], function(){this.setExport(symbol,Parent)});
 });
 await m.evaluate();
 const {Child,Forward}=m.namespace;
 assert.equal(Object.getPrototypeOf(Child),Parent);
 assert.equal(new Child(5).read(),2);
 assert.deepEqual(new Child(5).args,[5]);
 assert.equal(new Child("replace"),replacement);
 assert.equal(replacement.count,2);
 assert.throws(()=>new Child("fail"),e=>e===sentinel);
 class Sub extends Forward {}
 const v=new Sub(1,undefined,3);
 assert.equal(v.target,Sub);
 assert.deepEqual(v.args,[1,undefined,3]);
 assert.throws(()=>new Forward("fail"),e=>e===sentinel);
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$SRC", &serde_json::to_string(&source).unwrap());
            let result =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &js])
                    .output()
                    .unwrap();
            assert!(
                result.status.success(),
                "{}\n{source}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}

#[test]
fn missing_guard_wrong_base_and_duplicate_super_check_fail_closed() {
    let isa = Isa::load().unwrap();
    for mutation in ["guard", "base", "duplicate"] {
        let mut abc = Abc::parse(O2.to_vec()).unwrap();
        let target = if mutation == "duplicate" {
            abc.methods
                .iter()
                .find(|m| m.name.ends_with("#Child"))
                .unwrap()
        } else {
            abc.module_entry(RECORD).unwrap()
        }
        .offset;
        let code = abc
            .methods
            .iter_mut()
            .find(|m| m.offset == target)
            .unwrap()
            .code
            .as_mut()
            .unwrap();
        let mut bytes = code.bytes.read().unwrap();
        let ins = code.decode(&isa).unwrap();
        let op = |name: &str| ins.iter().find(|i| i.name == name).unwrap();
        match mutation {
            "guard" => {
                let i = op("throw.undefinedifholewithname");
                let nop = (0..=255u8)
                    .find(|b| isa.decode(&[*b]).is_ok_and(|ops| ops[0].name == "nop"))
                    .unwrap();
                bytes[i.offset as usize..(i.offset + i.size) as usize].fill(nop);
            }
            "base" => {
                let i = op(abcde::sendable::DEFINE);
                bytes[(i.offset + i.size - 1) as usize] = 8;
            }
            _ => {
                let i = op("throw.ifsupernotcorrectcall");
                assert_eq!(i.operand(0).unwrap(), 1);
                bytes[(i.offset + i.size - 1) as usize] = 0;
            }
        }
        code.bytes = bytes.into();
        let err = module::recover_module(&abc, RECORD, &isa).err().unwrap();
        let text = format!("{err:#}");
        assert!(
            text.contains("unproven_import_tdz")
                || text.contains("unsupported_sendable_class")
                || text.contains("unsupported_super_protocol")
                || text.contains("out of bounds"),
            "{mutation} {text}"
        );
    }
}
