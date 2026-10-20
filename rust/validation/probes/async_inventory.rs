use abcde::{
    abc::Abc,
    isa::{Isa, OperandKind},
    metadata::Literal,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

fn add(counts: &mut BTreeMap<String, usize>, key: impl Into<String>) {
    *counts.entry(key.into()).or_default() += 1;
}

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("ABC path required");
    let abc = Abc::parse(fs::read(path)?)?;
    let isa = Isa::load()?;
    let mut counts = BTreeMap::new();
    let mut kinds = BTreeMap::new();
    let mut body_unknowns = BTreeMap::new();
    let mut class_async = BTreeSet::new();
    let mut class_records = BTreeSet::new();
    let mut samples = BTreeMap::<String, (usize, u32)>::new();
    let mut async_records = BTreeSet::new();
    let mut simple_no_await = BTreeSet::new();
    for m in &abc.methods {
        let Some(code) = &m.code else { continue };
        let ins = code.decode(&isa)?;
        add(&mut counts, "decoded_methods");
        for i in ins.iter().filter(|i| i.name == "defineclasswithbuffer") {
            let op = i
                .operands
                .iter()
                .find(|o| o.kind == OperandKind::LiteralId)
                .unwrap();
            let values = abc.literals(abc.resolve_id(m, u32::try_from(op.value)?)?)?;
            for literal in &values {
                if let Literal::Method { offset, kind } = literal {
                    if let Some(child) = abc.method(*offset) {
                        if child.function_kind() == 4 {
                            class_async.insert(*offset);
                            class_records.insert(m.class_name.clone());
                            add(&mut kinds, format!("kind4_class_literal_{kind:?}"));
                        }
                    }
                }
            }
        }
        if !ins.iter().any(|i| i.name == "asyncfunctionenter") {
            continue;
        }
        add(&mut counts, format!("async_kind_{}", m.function_kind()));
        if !matches!(m.function_kind(), 4 | 6) {
            continue;
        }
        async_records.insert(m.class_name.clone());
        let awaits = ins
            .iter()
            .filter(|i| i.name == "asyncfunctionawaituncaught")
            .count();
        let bucket = if awaits == 0 {
            "zero"
        } else if awaits == 1 {
            "one"
        } else {
            "many"
        };
        add(&mut counts, format!("standard_{bucket}_await"));
        add(
            &mut counts,
            format!("kind{}_{bucket}_await", m.function_kind()),
        );
        add(
            &mut counts,
            format!(
                "standard_{}_try",
                if code.tries.len() == 1 {
                    "one"
                } else {
                    "multiple"
                }
            ),
        );
        let entry = samples.entry(bucket.into()).or_insert((usize::MAX, 0));
        if ins.len() < entry.0 {
            *entry = (ins.len(), m.offset);
        }
        let mut unknown = BTreeSet::new();
        for i in &ins {
            if abcde::effects::effect(i) == abcde::effects::Effect::Unproven
                && !matches!(
                    i.name.as_str(),
                    "asyncfunctionenter"
                        | "asyncfunctionresolve"
                        | "asyncfunctionreject"
                        | "asyncfunctionawaituncaught"
                        | "suspendgenerator"
                        | "resumegenerator"
                        | "getresumemode"
                )
            {
                unknown.insert(i.name.clone());
            }
        }
        for name in &unknown {
            add(&mut body_unknowns, format!("{bucket}:{name}"));
        }
        if unknown.is_empty() {
            add(
                &mut counts,
                format!("{bucket}_no_other_unproven_effect_opcode"),
            );
        }
        if awaits == 0 && code.tries.len() == 1 {
            add(&mut counts, "zero_await_one_try");
            if unknown.is_empty() {
                add(
                    &mut counts,
                    "zero_await_one_try_no_other_unproven_effect_opcode",
                );
            }
            if !ins.iter().any(|i| abcde::cfg::is_jump(&i.name)) {
                add(&mut counts, "zero_await_one_try_no_jump");
                if unknown.is_empty() {
                    add(
                        &mut counts,
                        "zero_await_one_try_no_jump_no_other_unproven_effect_opcode",
                    );
                    add(
                        &mut counts,
                        format!(
                            "kind{}_zero_await_one_try_no_jump_no_other_unproven_effect_opcode",
                            m.function_kind()
                        ),
                    );
                    simple_no_await.insert(m.offset);
                }
            }
        }
    }
    counts.insert("unique_kind4_class_methods".into(), class_async.len());
    counts.insert(
        "kind4_class_methods_zero_await_one_try_no_jump_no_other_unproven_effect_opcode".into(),
        class_async.intersection(&simple_no_await).count(),
    );
    counts.insert(
        "records_defining_kind4_class_methods".into(),
        class_records.len(),
    );
    counts.insert(
        "records_with_standard_async_methods".into(),
        async_records.len(),
    );
    let mut current_errors = BTreeMap::new();
    for (bucket, (_, offset)) in samples {
        let m = abc.method(offset).unwrap();
        let error = match abcde::decompile(&abc, m, &isa) {
            Ok(_) => "emitted".into(),
            Err(e) => format!("{e:#}"),
        };
        current_errors.insert(bucket, error);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "date":"2026-10-19", "abc_version":abc.version, "engine_version":"0.11.0+dependency-warning",
            "counts":counts, "class_literal_occurrences":kinds,
            "methods_with_other_unproven_effect_opcodes":body_unknowns,
            "current_minimal_sample_method_errors":current_errors,
            "limitations":["Static counts are not recovery or semantic equivalence counts.", "Effect classification is not complete opcode lowering support.", "Class references may repeat; unique methods and occurrence counts are separate.", "No Ark VM differential execution performed."]
        }))?
    );
    Ok(())
}
