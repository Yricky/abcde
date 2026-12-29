use abcde::{abc::Abc, isa::Isa};

#[test]
fn sendable_heritage_hole_reports_missing_shared_semantics_not_value_leak() {
    let abc = Abc::parse(include_bytes!("fixtures/sendable/o2.abc").to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name == "func_main_0")
        .unwrap();
    let isa = Isa::load().unwrap();
    let instructions = method.code.as_ref().unwrap().decode(&isa).unwrap();
    assert!(instructions.iter().any(|i| i.name == "ldhole"));
    assert!(
        instructions
            .iter()
            .any(|i| i.name == "callruntime.definesendableclass")
    );
    let error = abcde::decompile(&abc, method, &isa).err().unwrap();
    let message = format!("{error:#}");
    assert!(message.contains("unsupported_sendable_class"), "{message}");
    assert!(message.contains("shared-class"), "{message}");
    assert!(!message.contains("unsupported_internal_value"), "{message}");
}

use abcde::{
    context::ContextIndex,
    module::{self, ModuleFormat},
    sendable,
};

#[test]
fn shared_field_declarations_keep_masks_and_index_ownership() {
    let abc = Abc::parse(include_bytes!("fixtures/sendable/o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let index = ContextIndex::build(&abc, &isa).unwrap();
    let [class] = index.sendable_classes.as_slice() else {
        panic!("expected exactly one shared definition")
    };
    assert_eq!(class.name, "Message");
    assert_eq!(class.fields[0].name, "value");
    assert!(!class.fields[0].is_static);
    assert_eq!(class.fields[0].type_mask, 1);
    assert_eq!(class.members[0].key, "read");
    assert!(index.creations.iter().any(|e| e.role == "constructor"
        && e.ownership_proven
        && e.target_method == Some(class.constructor)));
    assert!(index.creations.iter().any(|e| e.role == "instance_method"
        && e.ownership_proven
        && e.target_method == Some(class.members[0].method)));
    assert!(
        !index
            .contexts
            .iter()
            .any(|c| c.method == class.constructor || c.method == class.members[0].method)
    );
    let module = module::recover_module(&abc, "&sendable&1", &isa).unwrap();
    assert!(module.emit(ModuleFormat::EcmaScript).is_err());
    assert!(module.simplified_source(ModuleFormat::EcmaScript).is_err());
    for source in [
        module.emit(ModuleFormat::ArkTs).unwrap(),
        module.simplified_source(ModuleFormat::ArkTs).unwrap(),
    ] {
        assert_eq!(source.matches("value: number;").count(), 1);
        assert_eq!(source.matches("use sendable").count(), 1);
        assert!(source.find("value: number;") < source.find("constructor("));
        assert!(!source.contains("value: number ="));
    }
}

#[test]
fn shared_module_recovers_native_directive_static_keys_and_both_import_phases() {
    for bytes in [
        include_bytes!("fixtures/sendable/fieldless-o0.abc").as_slice(),
        include_bytes!("fixtures/sendable/fieldless-o2.abc").as_slice(),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let isa = Isa::load().unwrap();
        let m = module::recover_module(&abc, "&shared&1", &isa).unwrap();
        let c = m.lowered.classes[0].sendable.as_ref().unwrap();
        assert!(c.fields.is_empty());
        assert_eq!(c.members.len(), 2);
        assert!(!c.members[0].is_static);
        assert!(c.members[1].is_static);
        let ops: Vec<_> = m
            .lowered
            .import_origins
            .iter()
            .map(|o| o.opcode.as_str())
            .collect();
        assert!(
            ops.contains(&"callruntime.ldlazysendablemodulevar")
                && ops.contains(&"callruntime.ldsendableexternalmodulevar"),
            "{ops:?}"
        );
        let full = m.emit(ModuleFormat::ArkTs).unwrap();
        let simple = m.simplified_source(ModuleFormat::ArkTs).unwrap();
        assert!(simple.contains("import lazy { Test }"), "{simple}");
        assert!(simple.contains("import { Other }"), "{simple}");
        assert_eq!(simple.matches("\"./extra\"").count(), 1, "{simple}");
        assert!(
            simple.contains("let MsgCodec = class MsgCodec")
                && simple.contains("export { MsgCodec };"),
            "{simple}"
        );
        assert!(
            !simple.contains("__abc_module_0") && !simple.contains("__abc_acc"),
            "{simple}"
        );
        assert!(full.contains("__abc_module_0 as MsgCodec"), "{full}");
        for source in [full, simple] {
            assert!(source.contains("class MsgCodec {"), "{source}");
            assert!(
                source.contains("constructor() {\n\t\t\"use sendable\";"),
                "{source}"
            );
            assert_eq!(source.matches("\"use sendable\";").count(), 1);
            assert!(
                source.contains("encode(arg0, arg1) {") && source.contains("static tag(arg0) {"),
                "{source}"
            );
            assert!(
                !source.contains("defineProperties") && !source.contains("[\"tag\"](arg0)"),
                "{source}"
            );
        }
    }
}

#[test]
fn non_lazy_shared_class_still_requires_ark_and_validated_method_metadata() {
    let mut abc = Abc::parse(include_bytes!("fixtures/sendable/eager.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let m = module::recover_module(&abc, "&eager&1", &isa).unwrap();
    let error = m.emit(ModuleFormat::EcmaScript).unwrap_err();
    assert!(
        format!("{error:#}").contains("unsupported_sendable_class"),
        "{error:#}"
    );
    assert!(m.simplified_source(ModuleFormat::EcmaScript).is_err());
    assert!(module::decompile(&abc, "&eager&1", &isa).is_err());
    assert!(
        m.emit(ModuleFormat::ArkTs)
            .unwrap()
            .contains("static encode(")
    );
    let class = m.lowered.classes[0].sendable.as_ref().unwrap();
    let owner = abc.method(class.owner_method).unwrap();
    let mut ins = owner
        .code
        .as_ref()
        .unwrap()
        .decode(&isa)
        .unwrap()
        .into_iter()
        .find(|i| i.name == sendable::DEFINE)
        .unwrap();
    ins.operands[4].value = 65536;
    assert!(sendable::decode(&abc, owner, &ins).is_err());
    let member = abc
        .methods
        .iter_mut()
        .find(|m| m.offset == class.members[0].method)
        .unwrap();
    member.name = "other".into();
    let err = module::recover_module(&abc, "&eager&1", &isa)
        .err()
        .unwrap();
    assert!(format!("{err:#}").contains("unrepresentable shared method"));
}

#[test]
fn arbitrary_shared_bases_and_unsafe_names_are_rejected() {
    let isa = Isa::load().unwrap();
    let mut abc = Abc::parse(include_bytes!("fixtures/sendable/eager.abc").to_vec()).unwrap();
    let owner = abc
        .methods
        .iter_mut()
        .find(|m| m.name == "func_main_0")
        .unwrap();
    let code = owner.code.as_mut().unwrap();
    let mut bytes = code.bytes.read().unwrap();
    let ldnull = (0..=255u8)
        .find(|&byte| isa.decode(&[byte]).is_ok_and(|v| v[0].name == "ldnull"))
        .unwrap();
    assert_eq!(code.decode(&isa).unwrap()[0].name, "ldhole");
    bytes[0] = ldnull;
    code.bytes = bytes.into();
    let err = module::recover_module(&abc, "&eager&1", &isa)
        .err()
        .unwrap();
    assert!(
        format!("{err:#}").contains("shared-class heritage"),
        "{err:#}"
    );
    let mut abc = Abc::parse(include_bytes!("fixtures/sendable/eager.abc").to_vec()).unwrap();
    let ctor = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#Codec"))
        .unwrap();
    ctor.name = "Reflect".into();
    let err = module::recover_module(&abc, "&eager&1", &isa)
        .err()
        .unwrap();
    assert!(format!("{err:#}").contains("shared class name"), "{err:#}");
}

#[test]
fn primitive_and_generic_unions_preserve_order_without_inventing_initializers() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/sendable-fields/o0.abc").as_slice(),
        include_bytes!("fixtures/sendable-fields/o2.abc"),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&sendable_fields&1", &isa).unwrap();
        let index = abcde::analysis::Index::module(&m).unwrap();
        index.dataflow().unwrap();
        let fields = index
            .expressions
            .iter()
            .find_map(|e| {
                if let abcde::ir::Expr::Class {
                    sendable_fields, ..
                } = e.node
                {
                    Some(sendable_fields)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            fields,
            &m.lowered.classes[0].sendable.as_ref().unwrap().fields
        );
        assert_eq!(
            fields.iter().map(|f| f.type_mask).collect::<Vec<_>>(),
            [1, 130, 68, 16, 3, 32, 160]
        );
        assert!(
            m.lowered
                .diagnostics
                .iter()
                .any(|s| s.contains("synthetic __abc_SharedType"))
        );
        for source in [
            m.emit(ModuleFormat::ArkTs).unwrap(),
            m.simplified_source(ModuleFormat::ArkTs).unwrap(),
        ] {
            let mut rest = source.as_str();
            for text in [
                "class Packet<__abc_SharedType>",
                "count: number;",
                "text: string | undefined;",
                "flag: boolean | null;",
                "stamp: bigint;",
                "mixed: number | string;",
                "payload: __abc_SharedType;",
                "other: __abc_SharedType | undefined;",
                "constructor(arg0)",
                "\"use sendable\";",
            ] {
                rest = rest
                    .split_once(text)
                    .unwrap_or_else(|| panic!("missing {text} in {source}"))
                    .1;
            }
            assert!(!rest.contains("count:"));
        }
    }
}

#[test]
fn lost_reference_names_retain_metadata_without_guessing_the_original_type() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/sendable-reference/o0.abc").as_slice(),
        include_bytes!("fixtures/sendable-reference/o2.abc"),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let index = ContextIndex::build(&abc, &isa).unwrap();
        assert_eq!(index.sendable_classes[0].fields[0].type_mask, 136);
        let err = module::recover_module(&abc, "&sendable_reference&1", &isa)
            .err()
            .unwrap();
        assert!(format!("{err:#}").contains("unsupported shared field type mask 0x88"));
    }
}

fn run_fixture(source: &str, checks: &str) {
    let script = checks.replace(
        "$MODULE",
        &serde_json::to_string(&source.replace("count: number;", "count;")).unwrap(),
    );
    let output =
        std::process::Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
            .args(["--input-type=module", "-e", &script])
            .output()
            .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn shared_defaults_rest_and_async_preserve_arity_and_evaluation() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/sendable-defaults/o0.abc").as_slice(),
        include_bytes!("fixtures/sendable-defaults/o2.abc"),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&sendable_defaults&1", &isa).unwrap();
        let index = abcde::analysis::Index::module(&m).unwrap();
        index.dataflow().unwrap();
        assert_eq!(m.lowered.async_origins.len(), 1);
        for source in [
            m.emit(ModuleFormat::ArkTs).unwrap(),
            m.simplified_source(ModuleFormat::ArkTs).unwrap(),
        ] {
            for text in [
                "constructor(arg0 = void 0)",
                "add(arg0, arg1 = void 0)",
                "size(arg0, ...arg1)",
                "static async total(arg0 = void 0, ...arg1)",
            ] {
                assert!(source.contains(text), "{source}");
            }
            // Run only this synthetic fixture, erasing its single TS annotation.
            let script = r#"
import assert from "node:assert/strict";
const C = (await import("data:text/javascript," + encodeURIComponent($MODULE))).M;
assert.deepEqual([C.length, C.prototype.add.length, C.prototype.size.length, C.first.length, C.total.length], [0,1,1,0,0]);
const v = new C();
assert.equal(v.add(4),11);
assert.equal(new C(5).add(4,0),9);
assert.equal(v.size(3,0,1),5);
assert.equal(C.first(),10);
assert.equal(C.first(7),7);
assert.equal(await C.total(undefined,1,2),3);
assert.equal(await C.total(Promise.resolve(8),1),9);
await assert.rejects(C.total(Promise.reject(new Error("sample"))), /sample/);
"#;
            run_fixture(&source, script);
        }
    }
}

#[test]
fn shared_length_cannot_exceed_fixed_parameter_slots() {
    let isa = Isa::load().unwrap();
    let mut abc = Abc::parse(include_bytes!("fixtures/sendable-defaults/o2.abc").to_vec()).unwrap();
    let member = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#add"))
        .unwrap();
    member.code.as_mut().unwrap().num_args = 3;
    let err = module::recover_module(&abc, "&sendable_defaults&1", &isa)
        .err()
        .unwrap();
    assert!(format!("{err:#}").contains("unrepresentable shared method"));
}

#[test]
fn shared_self_is_the_owning_constructor_even_for_detached_methods() {
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/sendable-self/o0.abc").as_slice(),
        include_bytes!("fixtures/sendable-self/o2.abc"),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&sendable_self&1", &isa).unwrap();
        assert_eq!(m.lowered.classes.len(), 2);
        let index = abcde::analysis::Index::module(&m).unwrap();
        index.dataflow().unwrap();
        for (n, origin) in m.lowered.classes.iter().enumerate() {
            let shared = origin.sendable.as_ref().unwrap();
            let binding = shared.binding.as_ref().unwrap();
            assert_eq!(binding.slot as usize, n);
            assert_eq!(binding.slots, 2);
            assert!(
                binding.environment_offset < origin.definition_offset
                    && origin.definition_offset < binding.store_offset
            );
            let reads = index
                .references
                .iter()
                .filter(|r| r.name == shared.name)
                .collect::<Vec<_>>();
            assert!(!reads.is_empty());
            for r in reads {
                let b = &index.bindings[r.binding.unwrap().0];
                assert_eq!(b.kind, abcde::analysis::BindingKind::ClassName);
                assert!(b.captured);
            }
        }
        for src in [
            m.emit(ModuleFormat::ArkTs).unwrap(),
            m.simplified_source(ModuleFormat::ArkTs).unwrap(),
        ] {
            run_fixture(
                &src,
                r#"
import assert from "node:assert/strict";
const {Memo,Other}=await import("data:text/javascript,"+encodeURIComponent($MODULE));
const detached=Memo.instance, self=Other.self;
const obj=detached.call(Other);
assert.ok(obj instanceof Memo);
assert.ok(obj.same(Memo));
assert.ok(!obj.same(Other));
assert.equal(await self.call(Memo),Other);
"#,
            );
        }
    }
}

#[test]
fn shared_self_rejects_foreign_levels_duplicate_stores_and_shadowing() {
    let isa = Isa::load().unwrap();
    for what in ["duplicate", "level", "shadow", "size", "missing"] {
        let mut abc = Abc::parse(include_bytes!("fixtures/sendable-self/o2.abc").to_vec()).unwrap();
        if what == "shadow" {
            abc.methods
                .iter_mut()
                .find(|m| m.name.ends_with("#Holder"))
                .unwrap()
                .name = "arg0".into();
        } else {
            let method = abc
                .methods
                .iter_mut()
                .find(|m| {
                    if what == "level" {
                        m.name.ends_with("#same")
                    } else {
                        m.name == "func_main_0"
                    }
                })
                .unwrap();
            let code = method.code.as_mut().unwrap();
            let instructions = code.decode(&isa).unwrap();
            let mut bytes = code.bytes.read().unwrap();
            let op = |name: &str| instructions.iter().find(|i| i.name == name).unwrap();
            let store = instructions
                .iter()
                .filter(|i| i.name == "callruntime.stsendablevar")
                .collect::<Vec<_>>();
            match what {
                "duplicate" => {
                    let [a, b] = store.as_slice() else { panic!() };
                    let data = bytes[a.offset as usize..(a.offset + a.size) as usize].to_vec();
                    bytes[b.offset as usize..(b.offset + b.size) as usize].copy_from_slice(&data);
                }
                "level" => bytes[op("callruntime.ldsendableclass").offset as usize + 2] = 1,
                "size" => bytes[op("callruntime.newsendableenv").offset as usize + 2] = 3,
                _ => {
                    let a = store[0];
                    let nop = (0..=255u8)
                        .find(|b| isa.decode(&[*b]).is_ok_and(|v| v[0].name == "nop"))
                        .unwrap();
                    bytes[a.offset as usize..(a.offset + a.size) as usize].fill(nop);
                }
            }
            code.bytes = bytes.into();
        }
        let err = module::recover_module(&abc, "&sendable_self&1", &isa)
            .err()
            .unwrap();
        assert!(
            format!("{err:#}").contains("unsupported_sendable_class"),
            "{what} {err:#}"
        );
    }
}

#[test]
fn shared_static_definitions_are_ordered_and_keep_initializer_provenance() {
    use sendable::StaticValue as V;
    let isa = Isa::load().unwrap();
    for bytes in [
        include_bytes!("fixtures/sendable-static/o0.abc").as_slice(),
        include_bytes!("fixtures/sendable-static/o2.abc"),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&sendable_static&1", &isa).unwrap();
        let index = abcde::analysis::Index::module(&m).unwrap();
        index.dataflow().unwrap();
        let class = m.lowered.classes[0].sendable.as_ref().unwrap();
        let initializer = class.static_initializer.as_ref().unwrap();
        assert_eq!(initializer.writes.len(), 6);
        assert!(initializer.writes.windows(2).all(|w| w[0] < w[1]));
        assert!(
            class.instruction_offset < initializer.definition_offset
                && initializer.definition_offset < initializer.call_offset
        );
        assert_eq!(
            class
                .fields
                .iter()
                .map(|f| f.initial_value.clone())
                .collect::<Vec<_>>(),
            vec![
                None,
                Some(V::Number(-12.0)),
                Some(V::Number(3.125)),
                Some(V::Bool(true)),
                Some(V::Undefined),
                Some(V::Null),
                Some(V::String("okay".into()))
            ]
        );
        assert!(m.emit(ModuleFormat::EcmaScript).is_err());
        for src in [
            m.emit(ModuleFormat::ArkTs).unwrap(),
            m.simplified_source(ModuleFormat::ArkTs).unwrap(),
        ] {
            assert!(src.contains("static first: number = -12;"));
            assert!(src.contains("static info: string | undefined;"));
            assert!(src.contains("static done: boolean = false;"));
            let src = src
                .replace(": string | undefined;", ";")
                .replace(": number =", " =")
                .replace(": boolean =", " =")
                .replace(": null =", " =")
                .replace(": string =", " =");
            run_fixture(
                &src,
                r#"
import assert from "node:assert/strict";
const {M,Flags}=await import("data:text/javascript,"+encodeURIComponent($MODULE));
assert.deepEqual(Object.keys(M),["first","pi","alive","info","end","text"]);
assert.deepEqual([M.read(),M.pi,M.alive,M.info,M.end,M.text],[-12,3.125,true,undefined,null,"okay"]);
assert.equal(Flags.done,false);
assert.equal(M.list().length,1);
assert.equal(M.list()[0].constructor,M);
assert.equal(new M().count,1);
"#,
            );
        }
    }
}

#[test]
fn reject_wrong_static_receivers_keys_and_escaping_results() {
    let isa = Isa::load().unwrap();
    for what in ["receiver", "reload", "key", "this", "return"] {
        let mut abc =
            Abc::parse(include_bytes!("fixtures/sendable-static/o2.abc").to_vec()).unwrap();
        let m = module::recover_module(&abc, "&sendable_static&1", &isa).unwrap();
        let class = m.lowered.classes[0].sendable.as_ref().unwrap();
        let target = if matches!(what, "receiver" | "reload") {
            class.owner_method
        } else {
            class.static_initializer.as_ref().unwrap().method
        };
        let code = abc
            .methods
            .iter_mut()
            .find(|m| m.offset == target)
            .unwrap()
            .code
            .as_mut()
            .unwrap();
        let ins = code.decode(&isa).unwrap();
        let mut bytes = code.bytes.read().unwrap();
        let at = |op: &str| ins.iter().position(|i| i.name == op).unwrap();
        match what {
            "receiver" => bytes[ins[at("callthis0")].offset as usize + 2] = 1,
            "reload" => bytes[ins[at("callthis0") + 1].offset as usize + 1] = 1,
            "key" => {
                let keys = ins
                    .iter()
                    .filter(|i| i.name == "definepropertybyname")
                    .map(|i| i.offset as usize + 2)
                    .collect::<Vec<_>>();
                bytes.copy_within(keys[0]..keys[0] + 2, keys[1]);
            }
            "this" => bytes[ins[at("definepropertybyname")].offset as usize + 4] = 0,
            _ => {
                *bytes.last_mut().unwrap() = (0..=255u8)
                    .find(|b| isa.decode(&[*b]).is_ok_and(|v| v[0].name == "return"))
                    .unwrap()
            }
        }
        code.bytes = bytes.into();
        let err = module::recover_module(&abc, "&sendable_static&1", &isa)
            .err()
            .unwrap();
        assert!(
            format!("{err:#}").contains("unsupported_"),
            "{what} {err:#}"
        );
    }
}
