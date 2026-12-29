//! Compare equivalent decoded predicates at original instruction PCs.
//! Preserve exception and branch offsets in both representations.
use abcde::{abc::Abc, isa::Isa};

#[test]
fn compact_predicates_keep_completion_and_pattern_proofs_with_the_same_polarity() {
    let isa = Isa::load().unwrap();
    let mut saw_false = false;
    for (bytes, name) in [
        (
            include_bytes!("fixtures/iterator-exit/o0.abc").as_slice(),
            "#first",
        ),
        (include_bytes!("fixtures/iterator-exit/o2.abc"), "#first"),
        (include_bytes!("fixtures/iterator-early/o2.abc"), "#scan"),
        (include_bytes!("fixtures/iterator-pattern/o2.abc"), "#pair"),
        (
            include_bytes!("fixtures/iterator-pattern/o2.abc"),
            "#consume",
        ),
        (
            include_bytes!("fixtures/iterator-nested-return/o2.abc"),
            "#deep",
        ),
    ] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc.methods.iter().find(|m| m.name.ends_with(name)).unwrap();
        let mut decoded = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let original = abcde::decompile_decoded_with_isa(&abc, method, &decoded, &isa).unwrap();
        let mut count = 0;
        for i in &mut decoded {
            let compact = match i.name.as_str() {
                "callruntime.istrue" => 35,
                "callruntime.isfalse" => {
                    saw_false = true;
                    36
                }
                _ => continue,
            };
            let mut alternate = isa.decode(&[compact]).unwrap().remove(0);
            alternate.offset = i.offset;
            alternate.size = i.size;
            *i = alternate;
            count += 1;
        }
        assert!(count > 0);
        let recovered = abcde::decompile_decoded_with_isa(&abc, method, &decoded, &isa).unwrap();
        assert_eq!(original.source, recovered.source);
        assert_eq!(
            original.lowered.function.body,
            recovered.lowered.function.body
        );
        assert_eq!(
            original.simplified_source().unwrap(),
            recovered.simplified_source().unwrap()
        );
        if name == "#first" {
            let pos = decoded.iter().position(|i| i.name == "istrue").unwrap();
            decoded[pos].name = "isfalse".into();
            let error = abcde::decompile_decoded_with_isa(&abc, method, &decoded, &isa)
                .err()
                .expect("inverted done test must be rejected");
            assert!(format!("{error:#}").contains("getiterator"));
        }
    }
    assert!(saw_false);
}
