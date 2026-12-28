use abcde::{abc::Abc, async_recovery, cfg::Graph, isa::Isa};

const O2: &[u8] = include_bytes!("fixtures/async-iteration/o2.abc");

#[test]
fn reject_spills_and_await_refreshes_require_proven_sources() {
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#collect"))
        .unwrap();
    let code = method.code.as_ref().unwrap().decode(&isa).unwrap();
    let pos = |pc| code.iter().position(|i| i.offset == pc).unwrap();
    let recovered = async_recovery::recover(method, &code).unwrap();
    Graph::build_with_layout(&recovered.instructions, &recovered.layout).unwrap();
    assert_eq!(recovered.origin.await_offsets, vec![0x7d]);
    for pc in [0x4, 0x58, 0x7f, 0xd9, 0xe4, 0x117, 0x12d] {
        assert!(
            recovered.origin.reject_carrier_copies.contains(&pc),
            "missing {pc:x}"
        );
        assert!(recovered.origin.removed_offsets.contains(&pc));
    }
    for (pc, n, r) in [
        (0x58, 1, 3),  // stale snapshot on a throwing property read
        (0x60, 0, 9),  // expose a live private alias
        (0x77, 1, 5),  // different snapshot just before await
        (0x81, 1, 8),  // copy depends on resume result
        (0x83, 0, 3),  // clobber an ordinary local
        (0x96, 0, 18), // spill to a parameter
        (0x9c, 1, 3),  // clobber the reject alias
        (0xd9, 1, 8),  // use an unproven alias in the close handler
        (0x12b, 0, 3), // resolve an ordinary value
    ] {
        let mut changed = code.clone();
        changed[pos(pc)].operands[n].value = r;
        assert!(
            async_recovery::recover(method, &changed).is_err(),
            "accepted mutation at {pc:x}"
        );
    }
}
