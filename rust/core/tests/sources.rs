//! Source adapters must preserve the engine's results and propagate host failures.
#![allow(dead_code)]
mod common;
use abcde::{
    abc::Abc,
    isa::Isa,
    source::{ByteSource, ReadError, Source, check_range},
};
use std::{cell::Cell, rc::Rc};

struct Paged {
    pages: Vec<Vec<u8>>,
    len: u64,
    fail: Rc<Cell<bool>>,
    reads: Rc<Cell<usize>>,
}
impl ByteSource for Paged {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_exact_at(&self, offset: u64, output: &mut [u8]) -> Result<(), ReadError> {
        if self.fail.get() {
            return Err(ReadError::Changed);
        }
        check_range(self.len, offset, output.len() as u64)?;
        self.reads.set(self.reads.get() + 1);
        for (index, byte) in output.iter_mut().enumerate() {
            let at = offset as usize + index;
            *byte = *self
                .pages
                .get(at / 7)
                .and_then(|p| p.get(at % 7))
                .ok_or_else(|| ReadError::Io("truncated backing store".into()))?;
        }
        Ok(())
    }
}
fn paged(bytes: &[u8], fail: Rc<Cell<bool>>, reads: Rc<Cell<usize>>) -> Source {
    Source::new(Paged {
        pages: bytes.chunks(7).map(<[u8]>::to_vec).collect(),
        len: bytes.len() as u64,
        fail,
        reads,
    })
}

#[test]
fn paged_and_memory_sources_produce_identical_decompiled_output() {
    // ldai 42; return
    let bytes = common::fixture(&[98, 42, 0, 0, 0, 100], 0, 3, &[], false);
    let fail = Rc::new(Cell::new(false));
    let reads = Rc::new(Cell::new(0));
    let memory = Abc::parse(bytes.clone()).unwrap();
    let paged = Abc::from_source(paged(&bytes, fail, reads.clone())).unwrap();
    let isa = Isa::load().unwrap();
    let expected = abcde::decompile(&memory, &memory.methods[0], &isa).unwrap();
    let actual = abcde::decompile(&paged, &paged.methods[0], &isa).unwrap();
    assert_eq!(actual.source, expected.source);
    assert_eq!(
        serde_json::to_value(&paged).unwrap(),
        serde_json::to_value(&memory).unwrap()
    );
    assert!(reads.get() > 0);
}

#[test]
fn source_failure_after_open_is_a_fallible_decode_error() {
    let bytes = common::fixture(&[101], 0, 3, &[], false);
    let fail = Rc::new(Cell::new(false));
    let abc = Abc::from_source(paged(&bytes, fail.clone(), Rc::new(Cell::new(0)))).unwrap();
    fail.set(true);
    let error = abcde::decompile(&abc, &abc.methods[0], &Isa::load().unwrap())
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("source_changed"));
}

#[test]
fn truncated_or_failing_backing_source_returns_errors_without_panicking() {
    let bytes = common::fixture(&[101], 0, 3, &[], false);
    assert!(
        Abc::from_source(paged(
            &bytes[..bytes.len() - 1],
            Rc::new(Cell::new(false)),
            Rc::new(Cell::new(0))
        ))
        .is_err()
    );
    let source = Source::new(Paged {
        pages: vec![vec![0; 7]],
        len: bytes.len() as u64,
        fail: Rc::new(Cell::new(false)),
        reads: Rc::new(Cell::new(0)),
    });
    let error = Abc::from_source(source).unwrap_err();
    assert!(format!("{error:#}").contains("truncated backing store"));
    assert!(
        Abc::from_source(paged(
            &bytes,
            Rc::new(Cell::new(true)),
            Rc::new(Cell::new(0))
        ))
        .is_err()
    );
}
