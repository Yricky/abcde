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
