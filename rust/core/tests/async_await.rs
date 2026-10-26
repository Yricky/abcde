use abcde::{abc::Abc, isa::Isa};
use std::process::Command;

fn fixture() -> (Abc, Isa) {
    (
        Abc::parse(include_bytes!("fixtures/async-await/input.abc").to_vec()).unwrap(),
        Isa::load().unwrap(),
    )
}

#[test]
fn compiler_await_methods_match_source_runtime() {
    for (level, bytes) in [
        (
            "O0",
            include_bytes!("fixtures/async-await/input.abc").as_slice(),
        ),
        (
            "O2",
            include_bytes!("fixtures/async-await/input-o2.abc").as_slice(),
        ),
    ] {
        assert_source_runtime(bytes, level, false);
        assert_source_runtime(bytes, level, true);
    }
}

fn assert_source_runtime(bytes: &[u8], level: &str, readable: bool) {
    let abc = Abc::parse(bytes.to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let mut generated = String::new();
    let mut names = Vec::new();
    for method in abc.methods.iter().filter(|m| m.function_kind() == 4) {
        let mut result = abcde::decompile(&abc, method, &isa)
            .unwrap_or_else(|e| panic!("{level} {}: {e:#}", method.name));
        if readable {
            result.source = abcde::emit::emit_with_imports(
                &abcde::simplify::function(&result.lowered.function),
                &result.lowered.imports,
            )
            .unwrap();
        }
        assert!(result.source.contains("await"));
        assert!(!result.lowered.async_origins[0].await_offsets.is_empty());
        if method.name.ends_with("caught") {
            assert!(result.source.contains("catch"), "{}", result.source);
            assert!(!result.lowered.exception_origins.is_empty());
        }
        generated.push_str(&result.source);
        let name = method.name.rsplit('#').next().unwrap();
        names.push(format!("{name}:{}", result.lowered.function.name));
    }
    generated.push_str(&format!("\nreturn {{{}}};", names.join(",")));
    let original = include_str!("fixtures/async-await/input.js").replace("export ", "")
        + "\nreturn {echo,caught,twice,optional};";
    let script = format!(
        r#"
const assert=require('node:assert/strict');
const original=new Function({original})(), generated=new Function({generated})();
async function observe(f,name,kind) {{
  const log=[]; const marker={{failure:1}};
  let value=kind==='false'?0:kind==='primitive'?42:kind==='promise'?Promise.resolve(42):
    kind==='reject'?Promise.reject(marker):kind==='getter'?{{get then(){{log.push('get');throw marker}}}}:
    {{get then(){{log.push('get');return resolve=>{{log.push('then');resolve(42)}}}}}};
  const p=f[name](value,log); log.push('returned');
  queueMicrotask(()=>log.push('microtask'));
  try{{log.push(['value',await p]);}}catch(e){{assert.equal(e,marker);log.push('rejected');}}
  return log.map(x=>x===marker?'caught-marker':x);
}}
(async()=>{{
for(const name of ['echo','caught','twice','optional']) for(const kind of ['primitive','false','promise','thenable','reject','getter']) {{
 assert.deepEqual(await observe(generated,name,kind),await observe(original,name,kind),name+' '+kind);
}}
async function observeOptional(f,variant) {{
 const log=[];
 Object.defineProperty(log,'maybe',{{get(){{
   log.push('read'); if(variant==='getterthrow')throw 'getter';
   if(variant==='null')return null; if(variant==='undefined')return undefined;
   return {{get(){{log.push('getcall');if(variant==='callthrow')throw 'call';return variant!=='false'}}}};
 }}}});
 log.finish=v=>{{log.push('finish');if(variant==='finishthrow')throw 'finish';return v+1;}};
 const result=await f.optional(Promise.resolve(7),log);
 assert.equal(log.filter(x=>x==='read').length,1);
 return [Array.from(log),result];
}}
for(const variant of ['null','undefined','false','true','getterthrow','callthrow','finishthrow']) {{
 assert.deepEqual(await observeOptional(generated,variant),await observeOptional(original,variant),variant);
}}
for(const f of [original,generated]) {{
 const marker={{}};
 await assert.rejects(f.caught(Promise.reject(marker),{{push(){{throw marker}}}}),e=>e===marker);
 let p; assert.doesNotThrow(()=>{{p=f.twice(1,{{push(){{throw marker}}}})}});
 await assert.rejects(p,e=>e===marker);
}}
}})().catch(e=>{{console.error(e);process.exitCode=1;}});
"#,
        original = serde_json::to_string(&original).unwrap(),
        generated = serde_json::to_string(&generated).unwrap()
    );
    let output = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
        .args(["-e", &script])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{level}: {}\n{generated}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn mutated_await_protocols_are_rejected() {
    let (abc, isa) = fixture();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("echo"))
        .unwrap();
    let instructions = isa
        .decode(&method.code.as_ref().unwrap().bytes.read().unwrap())
        .unwrap();
    let index = instructions
        .iter()
        .position(|i| i.name == "asyncfunctionawaituncaught")
        .unwrap();
    for (delta, operand, value) in [
        (0, 0, 1),
        (1, 0, 1),
        (2, 0, 1),
        (4, 0, 0),
        (8, 0, 2),
        (9, 1, 0),
        (10, 0, 2),
        (11, 0, 0),
    ] {
        let mut changed = instructions.clone();
        changed[index + delta].operands[operand].value = value;
        assert!(
            abcde::async_recovery::recover(method, &changed).is_err(),
            "accepted mutation at {delta}"
        );
    }
    let mut changed = instructions.clone();
    changed[index + 13].operands[0].value = instructions[index + 7].operand(0).unwrap();
    assert!(
        abcde::async_recovery::recover(method, &changed).is_err(),
        "resume mode must stay unobservable"
    );
    let mut changed = instructions.clone();
    changed[index + 3].name = "nop".into();
    assert!(abcde::async_recovery::recover(method, &changed).is_err());
    let mut changed = instructions.clone();
    changed[index - 1].name = "jmp".into();
    changed[index - 1].operands[0].value =
        i64::from(changed[index + 1].offset) - i64::from(changed[index - 1].offset);
    assert!(abcde::async_recovery::recover(method, &changed).is_err());
}

#[test]
fn user_catch_dispatch_and_resume_scratch_are_proved() {
    let (abc, isa) = fixture();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("caught"))
        .unwrap();
    let instructions = isa
        .decode(&method.code.as_ref().unwrap().bytes.read().unwrap())
        .unwrap();
    let index = instructions
        .iter()
        .position(|i| i.name == "asyncfunctionawaituncaught")
        .unwrap();
    let original = method.code.as_ref().unwrap().bytes.read().unwrap();
    let recovered = abcde::async_recovery::recover(method, &instructions).unwrap();
    assert_eq!(
        method.code.as_ref().unwrap().bytes.read().unwrap(),
        original
    );
    assert_eq!(recovered.layout.regions.len(), 1);
    let mut changed = instructions.clone();
    let catch = changed
        .iter()
        .position(|i| i.offset == recovered.layout.regions[0].handler)
        .unwrap();
    changed[catch].name = "lda".into();
    changed[catch].operands[0].value = instructions[index + 4].operand(0).unwrap();
    assert!(abcde::async_recovery::recover(method, &changed).is_err());
    let (mut changed_abc, _) = fixture();
    let changed = changed_abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("caught"))
        .unwrap();
    let region = &mut changed.code.as_mut().unwrap().tries[0];
    let end = region.start + region.length;
    region.start = instructions[index + 1].offset;
    region.length = end - region.start;
    assert!(abcde::async_recovery::recover(changed, &instructions).is_err());
}

#[test]
fn late_resume_constant_requires_dominance_on_exception_edges() {
    let abc = Abc::parse(include_bytes!("fixtures/async-await/input-o2.abc").to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("twice"))
        .unwrap();
    let mut instructions = isa
        .decode(&method.code.as_ref().unwrap().bytes.read().unwrap())
        .unwrap();
    let constant = instructions
        .iter()
        .position(|i| i.name == "ldai" && i.operand(0).ok() == Some(1))
        .unwrap();
    let call = instructions
        .iter()
        .position(|i| i.name == "callthis1")
        .unwrap();
    // Move the same unique ldai 1 / sta definition after a property getter.
    // First allow this late definition: the original wrapper exits on error,
    // so its exceptional path cannot reach a later await.
    for (from, to) in [(constant, call - 1), (constant + 1, call)] {
        let mut moved = instructions[from].clone();
        moved.offset = instructions[to].offset;
        moved.size = instructions[to].size;
        instructions[to] = moved;
        instructions[from].name = "nop".into();
        instructions[from].operands.clear();
        instructions[from].acc = abcde::isa::AccEffect::None;
    }
    abcde::async_recovery::recover(method, &instructions).unwrap();
    // Add a genuine user exception edge that skips the definition and resumes
    // at the await. Definite numeric-one must now fail at the comparison.
    let mut changed_abc =
        Abc::parse(include_bytes!("fixtures/async-await/input-o2.abc").to_vec()).unwrap();
    let changed = changed_abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("twice"))
        .unwrap();
    let getter = instructions[..call - 1]
        .iter()
        .find(|i| i.name == "ldobjbyname")
        .unwrap();
    let await_pc = instructions
        .iter()
        .find(|i| i.name == "asyncfunctionawaituncaught")
        .unwrap()
        .offset;
    changed.code.as_mut().unwrap().tries.insert(
        0,
        abcde::abc::TryRegion {
            start: getter.offset,
            length: instructions[call - 1].offset - getter.offset,
            catches: vec![abcde::abc::Catch {
                type_index: 0,
                handler_pc: await_pc,
                code_size: 0,
            }],
        },
    );
    let error = abcde::async_recovery::recover(changed, &instructions)
        .err()
        .expect("exception bypass must not certify a late constant");
    assert!(error.to_string().contains("resume mode"), "{error:#}");
}

#[test]
fn removing_wrapper_must_not_expose_a_shadowed_user_catch() {
    let (mut abc, isa) = fixture();
    let method = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("caught"))
        .unwrap();
    let code = method.code.as_mut().unwrap();
    code.tries.swap(0, 1);
    let instructions = isa.decode(&code.bytes.read().unwrap()).unwrap();
    let error = abcde::async_recovery::recover(method, &instructions)
        .err()
        .expect("serialized catch precedence must be preserved");
    assert!(error.to_string().contains("dispatch order"), "{error:#}");
}
