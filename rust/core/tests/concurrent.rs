use abcde::abc::Abc;
use std::collections::BTreeSet;

const O0: &[u8] = include_bytes!("fixtures/concurrent/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/concurrent/o2.abc");

#[test]
fn concurrent_imports_distinguish_an_empty_dependency_set_from_no_annotation() {
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let mut seen = 0;
        for method in &abc.methods {
            let requests = abc.concurrent_requests(method).unwrap();
            if method.function_kind() != 7 {
                assert!(requests.is_none());
                continue;
            }
            seen += 1;
            let expected = if method.name.ends_with("#ignore") {
                BTreeSet::new()
            } else if method.name.ends_with("#nested") {
                BTreeSet::from([0])
            } else {
                BTreeSet::from([0, 1])
            };
            assert_eq!(requests, Some(expected));
        }
        assert_eq!(seen, 4);
    }
}

#[test]
fn malformed_annotation_key_tag_count_and_duplicate_are_rejected() {
    let mut abc = Abc::parse(O2.to_vec()).unwrap();
    let job = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#run"))
        .unwrap();
    let pc = *job
        .annotations
        .iter()
        .find(|&&pc| O2[pc as usize + 2..][..2] == [3, 0])
        .unwrap();
    job.annotations.push(pc);
    assert!(
        abc.concurrent_requests(
            abc.methods
                .iter()
                .find(|m| m.name.ends_with("#run"))
                .unwrap()
        )
        .is_err()
    );
    let pc = pc as usize;
    for (at, len) in [(pc + 2, 2), (pc + 4, 4), (pc + 4 + 8 * 3, 1)] {
        let mut invalid = O2.to_vec();
        invalid[at..at + len].fill(0xff);
        let abc = Abc::parse(invalid).unwrap();
        let job = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#run"))
            .unwrap();
        assert!(abc.concurrent_requests(job).is_err());
    }
}
