use abcde::{
    abc::Abc,
    analysis::Index,
    context::ContextIndex,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

#[test]
fn only_verified_function_creations_can_capture_new_target() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/new-target-capture/o0.abc").as_slice(),
        include_bytes!("fixtures/new-target-capture/o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&new_target_capture&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        let contexts = ContextIndex::build(&abc, &isa).unwrap();
        for name in ["#Factory", "#delayed"] {
            let parent = contexts
                .contexts
                .iter()
                .find(|c| {
                    c.role == "function" && abc.method(c.method).unwrap().name.ends_with(name)
                })
                .unwrap();
            let template = contexts.lower_template(&abc, &isa, &parent.id).unwrap();
            Index::template(&template).unwrap().dataflow().unwrap();
            assert!(
                contexts
                    .contexts
                    .iter()
                    .any(|c| c.parent_context.as_deref() == Some(&parent.id))
            );
        }
        for src in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            let script = r#"
const assert=require('node:assert/strict'),vm=require('node:vm');
(async()=>{
    const m=new vm.SourceTextModule($SRC);await m.link(()=>assert.fail());await m.evaluate();
    const {Factory,delayed}=m.namespace;
    const obj={}, value={};
    const read=Factory.call(obj,value);
    assert.deepEqual(read.call(null),[undefined,obj,value]);
    const [target,receiver,original]=new Factory(value)();
    assert.equal(target,Factory);assert.equal(receiver.value,value);assert.equal(original,value);
    function Other(){}
    const other=Reflect.construct(Factory,[value],Other)();
    assert.equal(other[0],Other);assert.equal(Object.getPrototypeOf(other[1]),Other.prototype);
    const capture=await delayed.call(obj,value);
    assert.deepEqual(capture.call(null),[undefined,obj,value]);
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
