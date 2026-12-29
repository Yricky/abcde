use abcde::{
    abc::Abc,
    analysis::Index,
    context::ContextIndex,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/shared-module/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/shared-module/o2.abc");
const ENTRY: &str = "&entry&1";
const SHARED: &str = "&shared&1";
const DEP: &str = "&ledger&1";

#[test]
fn eager_and_lazy_consumers_preserve_original_ark_dependency_identity() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let index = ContextIndex::build(&abc, &isa).unwrap();
        for record in [ENTRY, DEP, "&lazy&1", SHARED] {
            let root = record == SHARED || record == DEP;
            let raw = abc.module_record(record).unwrap().unwrap();
            assert_eq!(raw.shared, root);
            assert_eq!(abc.has_shared_request(&raw).unwrap(), record != DEP);
            assert!(
                index
                    .records
                    .iter()
                    .any(|r| r.record == record && r.verified_root)
            );
            let m = module::recover_module(&abc, record, &isa).unwrap();
            assert_eq!(m.metadata.shared, root);
            assert_eq!(
                m.metadata.shared_requests,
                if record == DEP { vec![] } else { vec![0] }
            );
            Index::module(&m).unwrap().dataflow().unwrap();
            assert!(module::decompile(&abc, record, &isa).is_err());
            assert!(m.emit(ModuleFormat::EcmaScript).is_err());
            assert!(m.simplified_source(ModuleFormat::EcmaScript).is_err());
            for source in [
                m.emit(ModuleFormat::ArkTs).unwrap(),
                m.simplified_source(ModuleFormat::ArkTs).unwrap(),
            ] {
                assert_eq!(source.starts_with(r#""use shared";"#), root, "{source}");
                assert_eq!(
                    source.contains("import lazy"),
                    m.metadata.has_lazy_requests(),
                    "{source}"
                );
                if record == SHARED {
                    assert!(source.find(DEP).unwrap() < source.find("labels").unwrap());
                    assert!(!source.contains("import \"&ledger&1\""));
                }
                if record == DEP {
                    assert!(source.contains("use sendable"))
                }
            }
        }
        for mode in [false, true] {
            let emit = |record| {
                let m = module::recover_module(&abc, record, &isa).unwrap();
                if mode {
                    m.simplified_source(ModuleFormat::ArkTs)
                } else {
                    m.emit(ModuleFormat::ArkTs)
                }
                .unwrap()
            };
            let script = r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
(async()=>{
    const dep=new vm.SourceTextModule($DEP),entry=new vm.SourceTextModule($ENTRY);
    await entry.link(id=>{assert.equal(id,"&ledger&1");return dep});await entry.evaluate();
    const a=entry.namespace.create();
    assert.ok(a instanceof dep.namespace.Ledger);assert.equal(a.getValue(),19);
})().catch(e=>{console.error(e);process.exitCode=1});
"#
            .replace("$DEP", &serde_json::to_string(&emit(DEP)).unwrap())
            .replace("$ENTRY", &serde_json::to_string(&emit(ENTRY)).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &script])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn shared_target_requires_an_unambiguous_export_and_a_real_esm_entry() {
    let isa = Isa::load().unwrap();
    for (key, value) in [("isSharedModule", 2), ("hasTopLevelAwait", 1)] {
        let mut abc = Abc::parse(O2.to_vec()).unwrap();
        let record = abc.classes.iter().find(|r| r.name == DEP).unwrap();
        let offset = record
            .fields
            .iter()
            .find(|f| abc.string(f.name_offset).unwrap() == key)
            .unwrap()
            .name_offset;
        let target = abc.classes.iter_mut().find(|r| r.name == DEP).unwrap();
        target
            .fields
            .iter_mut()
            .find(|f| f.name_offset == offset)
            .unwrap()
            .value = Some(value);
        assert!(module::recover_module(&abc, ENTRY, &isa).is_err());
    }
    let mut abc = Abc::parse(O2.to_vec()).unwrap();
    let id = abc.module_entry(DEP).unwrap().offset;
    abc.methods
        .iter_mut()
        .find(|m| m.offset == id)
        .unwrap()
        .code
        .as_mut()
        .unwrap()
        .num_args += 1;
    assert!(module::recover_module(&abc, ENTRY, &isa).is_err());

    // Replace only the target export name, retaining the consumer's request.
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let mut bytes = O2.to_vec();
    let target = abc.module_record(DEP).unwrap().unwrap().offset as usize;
    let request = abc.module_record(ENTRY).unwrap().unwrap().offset as usize;
    let other = bytes[request + 8..request + 12].to_vec();
    // No requests or imports in ledger. Its first local export starts at +20.
    bytes[target + 24..target + 28].copy_from_slice(&other);
    let abc = Abc::parse(bytes).unwrap();
    let failure = module::recover_module(&abc, ENTRY, &isa).err().unwrap();
    assert!(
        format!("{failure:#}").contains("missing or ambiguous local export"),
        "{failure:#}"
    );
}

#[test]
fn lazy_reexports_reuse_live_bindings_and_preserve_phase_identity() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/lazy-reexport/o0.abc").as_slice(),
        include_bytes!("fixtures/lazy-reexport/o2.abc"),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&lazy_reexport&1", &isa).unwrap();
        assert!(m.emit(ModuleFormat::EcmaScript).is_err());
        assert_eq!(m.metadata.indirect_exports.len(), 4);
        assert_eq!(m.metadata.module_requests.len(), 2);
        let full = m.emit(ModuleFormat::ArkTs).unwrap();
        let simple = m.simplified_source(ModuleFormat::ArkTs).unwrap();
        assert!(
            full.contains("export { __abc_import_") && full.contains(" as current };"),
            "{full}"
        );
        assert!(
            simple.contains("export { value };")
                && simple.contains("export { value as current };")
                && simple.contains("export { update as change };"),
            "{simple}"
        );
        for source in [full, simple] {
            assert_eq!(source.matches("import lazy ").count(), 2);
            assert_eq!(
                source
                    .lines()
                    .filter(|line| line.starts_with("export {") && line.contains(" from "))
                    .count(),
                1
            );
            assert!(source.contains("export { sync as eager } from \"./dep\";"));
        }
        let mut wrong = m.metadata.clone();
        let entry = wrong
            .indirect_exports
            .iter_mut()
            .find(|e| e.export_name == "current")
            .unwrap();
        entry.import_name = "sync".into();
        let err = abcde::emit::emit_module_with_format(
            m.body(),
            &m.lowered.imports,
            &wrong,
            ModuleFormat::ArkTs,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("unsupported_lazy_indirect_export"));
    }
}

#[test]
fn lazy_reexport_from_shared_record_resolves_a_local_target() {
    let abc = Abc::parse(include_bytes!("fixtures/lazy-reexport/shared.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = module::recover_module(&abc, "&shared_reexport&1", &isa).unwrap();
    assert_eq!(m.metadata.shared_requests, vec![0]);
    assert!(m.lowered.import_origins.is_empty());
    let s = m.simplified_source(ModuleFormat::ArkTs).unwrap();
    assert!(
        s.contains("import lazy { Ledger }") && s.contains("export { Ledger as Store };"),
        "{s}"
    );
    assert_eq!(s.matches("&ledger&1").count(), 1);
}
