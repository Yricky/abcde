//! Forward CFG receiver proofs and captured-this guards from public es2abc fixtures.
use abcde::{abc::Abc, isa::Isa, module};
use std::process::Command;
const RECORD: &str = "&constructor_branches&1";
const FIXTURES: [&[u8]; 2] = [
    include_bytes!("fixtures/constructor-branches/o0.abc"),
    include_bytes!("fixtures/constructor-branches/o2.abc"),
];
#[test]
fn branched_captured_constructor_preserves_receiver_and_effects() {
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let result = module::decompile(&abc, RECORD, &Isa::load().unwrap()).unwrap();
        for source in [result.source.clone(), result.simplified_source().unwrap()] {
            let script = format!(
                r#"
const vm=require('node:vm'), assert=require('node:assert/strict');
async function run(source) {{
 const c=vm.createContext({{}});
 vm.runInContext(`let events=[], mode='normal';const token={{}}, shared={{value:91}};
 globalThis.BranchBase=class{{constructor(value){{events.push([value,new.target.name]);if(mode==='throw')throw token;if(mode==='object'||mode==='fieldthrow')return shared;this.value=value}}}};`,c);
 const m=new vm.SourceTextModule(source,{{context:c}}); await m.link(()=>{{throw Error('import')}}); await m.evaluate();c.ns=m.namespace;
 return vm.runInContext(`let observations=[];const callback=()=>42;
 for(const v of [undefined,0,19])for(const cb of [undefined,callback,3]){{const x=new ns.BranchCaptured(v,cb);observations.push([x.value,x.read(),x.marker,x.callback===callback])}}
 for(const enabled of [true,false]){{const x=new ns.BranchPlain(undefined,enabled);observations.push([x.value,x.marker])}}
 class Child extends ns.BranchCaptured{{}}const child=new Child(31);observations.push([child.read(),Object.getPrototypeOf(child)===Child.prototype]);
 mode='object';const object=new ns.BranchCaptured(5);observations.push([object===shared,object.read(),object.marker]);
 mode='fieldthrow';Object.defineProperty(shared,'marker',{{set(v){{events.push(['marker',v]);throw token}}}});try{{new ns.BranchCaptured(9)}}catch(e){{observations.push([e===token,shared.read()])}}
 mode='throw';try{{new ns.BranchCaptured()}}catch(e){{observations.push(e===token)}}
 JSON.stringify([observations,events]);`,c);
}}
(async()=>assert.equal(await run({actual}),await run({original})))().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                actual = serde_json::to_string(&source).unwrap(),
                original =
                    serde_json::to_string(include_str!("fixtures/constructor-branches/source.ts"))
                        .unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

fn rejects(edit: impl FnOnce(&mut abcde::abc::Code, &mut Vec<u8>), expected: &str) {
    let mut abc = Abc::parse(FIXTURES[0].to_vec()).unwrap();
    let code = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#BranchCaptured"))
        .unwrap()
        .code
        .as_mut()
        .unwrap();
    let mut bytes = code.bytes.read().unwrap();
    edit(code, &mut bytes);
    code.bytes = bytes.into();
    let error = module::decompile(&abc, RECORD, &Isa::load().unwrap())
        .err()
        .expect("must reject");
    assert!(format!("{error:#}").contains(expected), "{error:#}");
}

#[test]
fn constructor_cfg_rejects_skipped_super_loops_and_binding_entry() {
    // First default-parameter branch skips super and its binding altogether.
    rejects(
        |_, b| b[0x17] = 0x49 - 0x16,
        "inconsistent super initialization",
    );
    // A backedge cannot repeatedly execute an owned environment or super.
    rejects(
        |_, b| b[0x17] = (-0x16_i8) as u8,
        "forward-only control flow",
    );
    // Branch into the saved-result / receiver-check sequence.
    rejects(
        |_, b| b[0x17] = 0x3c - 0x16,
        "branch enters binding sequence",
    );
}

#[test]
fn constructor_rejects_unowned_writes_early_capture_and_undefined_return() {
    // Slot seed must contain hidden this, not an arbitrary user argument.
    rejects(|_, b| b[7] = 11, "expected saved result");
    // Replace the restored super result by undefined, primitive, or object.
    for value in [0, 1, 4] {
        // ldundefined, ldnull, createemptyobject
        rejects(
            |_, b| {
                b[0x45] = value;
                b[0x46] = 213;
            },
            "arbitrary captured receiver assignment",
        );
    }
    // A valid function definition before super would expose the erased Hole seed.
    rejects(
        |_, b| {
            let definition = b[0x6c..0x71].to_vec();
            b[0x18..0x1d].copy_from_slice(&definition);
        },
        "closure captures uninitialized receiver",
    );
    // A final undefined value cannot silently fall back to native initialized this.
    rejects(
        |_, b| {
            b[0x87] = 0;
            b[0x88] = 213;
            b[0x89..0x8c].fill(213);
        },
        "unsupported_derived_return",
    );
}

#[test]
fn captured_receiver_cannot_be_overwritten_by_a_closure() {
    let mut abc = Abc::parse(FIXTURES[0].to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let code = abc
        .methods
        .iter_mut()
        .find(|m| {
            m.code.as_ref().is_some_and(|c| {
                c.decode(&isa)
                    .unwrap()
                    .iter()
                    .any(|i| i.name == "throw.ifsupernotcorrectcall")
                    && !m.name.contains("Branch")
            })
        })
        .unwrap()
        .code
        .as_mut()
        .unwrap();
    let mut bytes = code.bytes.read().unwrap();
    // ldundefined; stlexvar 0,0 before the arrow's original this load.
    let store = isa.decode(&[0x3d, 0]).unwrap();
    assert_eq!(store[0].name, "stlexvar");
    bytes.splice(0..0, [0, 0x3d, 0]);
    code.bytes = bytes.into();
    let error = module::decompile(&abc, RECORD, &isa)
        .err()
        .expect("must reject");
    assert!(
        format!("{error:#}").contains("captured receiver write"),
        "{error:#}"
    );
}

#[test]
fn initialized_ordinary_capture_does_not_certify_a_receiver_guard() {
    let mut abc = Abc::parse(FIXTURES[0].to_vec()).unwrap();
    let isa = Isa::load().unwrap();
    let code = abc
        .methods
        .iter_mut()
        .find(|m| {
            m.code.as_ref().is_some_and(|c| {
                let instructions = c.decode(&isa).unwrap();
                instructions.iter().any(|i| i.name == "ldlexvar")
                    && !instructions
                        .iter()
                        .any(|i| i.name == "throw.ifsupernotcorrectcall")
            })
        })
        .unwrap()
        .code
        .as_mut()
        .unwrap();
    let instructions = code.decode(&isa).unwrap();
    let read = instructions.iter().find(|i| i.name == "ldlexvar").unwrap();
    let end = (read.offset + read.size) as usize;
    let mut bytes = code.bytes.read().unwrap();
    bytes.splice(end..end, [254, 7, 0]);
    code.bytes = bytes.into();
    let error = module::decompile(&abc, RECORD, &isa)
        .err()
        .expect("must reject");
    assert!(
        format!("{error:#}").contains("unpaired duplicate check or invalid mode"),
        "{error:#}"
    );
}

#[test]
fn captured_constructor_rejects_double_super_and_nontransparent_handler() {
    rejects(
        |_, b| {
            let protocol = b[0x36..0x49].to_vec();
            b.splice(0x87..0x87, protocol);
        },
        "multiple super calls",
    );
    rejects(
        |code, b| {
            let handler = b.len() as u32;
            b.extend([254, 0]); // throw
            code.tries.push(abcde::abc::TryRegion {
                start: 0x36,
                length: 4,
                catches: vec![abcde::abc::Catch {
                    type_index: 0,
                    handler_pc: handler,
                    code_size: 0,
                }],
            });
        },
        "try must contain only receiver reloads",
    );
}
