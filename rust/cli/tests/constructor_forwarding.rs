//! Real compiler default-derived constructors forward actual arguments without iterator hooks.
use abcde::{abc::Abc, isa::Isa, module};
use std::process::Command;

const RECORD: &str = "&constructor_forwarding&1";
const FIXTURES: [&[u8]; 2] = [
    include_bytes!("fixtures/constructor-forwarding/o0.abc"),
    include_bytes!("fixtures/constructor-forwarding/o2.abc"),
];

#[test]
fn compiler_forwarding_preserves_actual_args_new_target_and_field_order() {
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let result = module::decompile(&abc, RECORD, &Isa::load().unwrap()).unwrap();
        let index = abcde::analysis::Index::method(&result.lowered).unwrap();
        let forwarded: Vec<_> = index
            .calls
            .iter()
            .filter(|site| site.forwards_all_arguments)
            .collect();
        assert!(!forwarded.is_empty());
        for site in forwarded {
            assert_eq!(site.kind, abcde::analysis::CallKind::Construct);
            assert_eq!(
                site.invocation.unwrap().opcode,
                "callruntime.supercallforwardallargs"
            );
            assert!(site.argument_count().is_none() && site.arguments_array.is_none());
            assert!(matches!(
                index.expressions[site.callee.0].node,
                abcde::ir::Expr::Super
            ));
            assert_eq!(
                index
                    .values()
                    .unwrap()
                    .trace(site.expression)
                    .unwrap()
                    .origins[0]
                    .root,
                abcde::analysis::values::Root::Constructed
            );
        }
        let simplified = result.simplified_source().unwrap();
        for recovered in [&result.source, &simplified] {
            let output = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e"])
                .arg(format!(r#"
const vm = require('node:vm');
const assert = require('node:assert/strict');
async function run(source, poisonIterators) {{
  const context = vm.createContext({{poisonIterators}});
  vm.runInContext(`
    let calls = [];
    let mode = 'normal';
    const token = {{}};
    const shared = {{}};
    globalThis.ForwardBase = class {{
      constructor() {{
        calls.push([arguments.length, arguments[0], arguments[1], arguments[2], new.target]);
        if (mode === 'throw') throw token;
        if (mode === 'object') return shared;
        this.base = 3;
      }}
    }};
    globalThis.forwardField = () => {{ throw token; }};
  `, context);
  const subject = new vm.SourceTextModule(source, {{context}});
  await subject.link(() => {{throw Error('unexpected import')}});
  await subject.evaluate();
  context.ns = subject.namespace;
  return vm.runInContext(`
    let observations = [ns.Symbol];
    const capture = (f) => {{ try {{ return f(); }} catch (e) {{ return e === token ? 'token' : e.name; }} }};
    for (const n of [0,1,3,31]) {{
      const args = Array.from({{length:n}}, (_,i) => i === 1 ? undefined : i + 10);
      const x = Reflect.construct(ns.Forward, args);
      const call = calls[calls.length - 1];
      observations.push([call[0], call[1], call[2], call[3],call[4]===ns.Forward,x.marker,x.base,Object.getPrototypeOf(x)===ns.Forward.prototype]);
    }}
    class Child extends ns.Forward {{}}
    const child = new Child('child', undefined);
    observations.push([calls[calls.length-1][4] === Child, child.marker, Object.getPrototypeOf(child)===Child.prototype]);
    mode='object';
    observations.push(new ns.Forward('object') === shared, new ns.Forward() === shared, shared.marker);
    mode='throw';
    observations.push(capture(() => new ns.Forward('throw')));
    mode='normal';
    observations.push(capture(() => new ns.FieldFailure('field')));
    const iteratorPrototype=Object.getPrototypeOf([][Symbol.iterator]());
    const savedNext=iteratorPrototype.next;
    const savedArray=Array.prototype[Symbol.iterator];
    const savedObject=Object.prototype[Symbol.iterator];
    const poison = () => {{ throw Error('iterator must not run'); }};
    if (poisonIterators) {{ iteratorPrototype.next=poison; Array.prototype[Symbol.iterator]=poison; Object.prototype[Symbol.iterator]=poison; }}
    let poisoned;
    try {{ const x=new ns.Forward('direct', undefined, 9); const c=calls[calls.length-1]; poisoned=[x.marker,c[0],c[1],c[2],c[3],c[4]===ns.Forward]; }}
    finally {{ iteratorPrototype.next=savedNext; Array.prototype[Symbol.iterator]=savedArray; if(savedObject===undefined) delete Object.prototype[Symbol.iterator]; else Object.prototype[Symbol.iterator]=savedObject; }}
    observations.push(poisoned);
    Object.setPrototypeOf(ns.Forward, class {{constructor() {{this.alternate=19;this.target=new.target}}}});
    const replaced=new ns.Forward('replaced');
    observations.push([replaced.alternate,replaced.marker,replaced.target===ns.Forward]);
    Object.setPrototypeOf(ns.Empty, null);
    observations.push(capture(() => new ns.Empty()));
    JSON.stringify(observations);
  `, context);
}}
(async () => {{
  const actual=await run({recovered}, true);
  const expected=await run({original}, false);
  assert.equal(actual, expected);
  // Old V8 (including Node 20) incorrectly iterates implicit constructor arguments.
  // Node 26 implements direct forwarding, so it can also check the poisoned oracle.
  if (Number(process.versions.node.split('.')[0]) >= 26) assert.equal(actual, await run({original}, true));
}})().catch(e => {{console.error(e);process.exitCode=1;}});
"#,
                    recovered=serde_json::to_string(recovered).unwrap(),
                    original=serde_json::to_string(include_str!("fixtures/constructor-forwarding/source.ts")).unwrap(),
                ))
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

fn edited(mut edit: impl FnMut(&mut abcde::abc::Code, &mut Vec<u8>)) -> Abc {
    let mut abc = Abc::parse(FIXTURES[1].to_vec()).unwrap();
    let code = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#Forward"))
        .unwrap()
        .code
        .as_mut()
        .unwrap();
    let mut bytes = code.bytes.read().unwrap();
    edit(code, &mut bytes);
    code.bytes = bytes.into();
    abc
}

fn rejects(edit: impl FnMut(&mut abcde::abc::Code, &mut Vec<u8>), expected: &str) {
    let abc = edited(edit);
    let error = module::decompile(&abc, RECORD, &Isa::load().unwrap())
        .err()
        .expect("must reject");
    assert!(format!("{error:#}").contains(expected), "{error:#}");
}

#[test]
fn forwarding_rejects_captured_functions_mutated_arguments_and_malformed_binding() {
    // The operand must denote this constructor, never new.target or a parameter.
    for operand in [0, 2, 3, 4] {
        rejects(
            |_, b| b[2] = operand,
            "forwarding requires original constructor",
        );
    }
    // Arguments creation/escape, preceding calls and argument-slot writes are
    // outside the canonical effect-free compiler prologue.
    for prefix in [
        vec![108, 97, 0],       // getunmappedargs; sta v0
        vec![0, 41, 0],         // ldundefined; callarg0
        vec![0, 97, 4],         // overwrite formal argument
        vec![0, 97, 1],         // overwrite hidden function
        vec![96, 3, 254, 7, 0], // early this guard
    ] {
        rejects(
            |_, b| {
                b.splice(0..0, prefix.clone());
            },
            "forwarding requires original constructor",
        );
    }
    rejects(
        |_, b| {
            b[4] = 3;
            b[11] = 3;
        },
        "invalid result register",
    );
    rejects(
        |_, b| b[6] = 0,
        "duplicate check does not test current this",
    );
    rejects(|_, b| b[9] = 0, "expected saved result");
    rejects(|_, b| b[11] = 1, "expected saved result");
    rejects(
        |_, b| {
            b.splice(3..3, [213]);
        },
        "expected saved result",
    );
    rejects(
        |_, b| {
            b.splice(30..32, [0]);
        },
        "unsupported_derived_return",
    );
    rejects(
        |_, b| *b.last_mut().unwrap() = 101,
        "unsupported_derived_return",
    );
    // Captured/explicit spread protocols remain unsupported.
    for opcode in [vec![185, 0, 0], vec![187, 0, 0, 0]] {
        rejects(
            |_, b| {
                b.splice(0..3, opcode.clone());
            },
            "unverified forwarding or captured constructor",
        );
    }
}

#[test]
fn erased_constructor_alias_cannot_escape_directly_or_inside_register_ranges() {
    // Use three locals: v0=receiver, v1=ordinary argument, v2=erased function alias.
    // FunctionObject is v3; hidden this is v5.
    for suffix in [
        vec![96, 2, 42, 0, 1], // function used as callee via ACC
        vec![0, 42, 0, 2],     // function passed as an explicit register
        vec![0, 115, 0, 2, 1], // callrange reads v1..v2
        vec![0, 49, 0, 2, 0],  // callthisrange receiver v0, args v1..v2
        vec![8, 0, 3, 0],      // newobjrange reads v0..v2
        vec![50, 0, 2, 1, 97, 1, 96, 0, 254, 7, 1, 96, 1],
        vec![96, 2, 97, 6], // function stored into an actual parameter
    ] {
        rejects(
            |code, b| {
                code.num_vregs = 3;
                let mut body = vec![96, 3, 97, 2];
                let mut forward = b[..12].to_vec();
                forward[2] = 2;
                forward[6] = 5;
                body.extend(forward);
                body.extend(&suffix);
                body.extend([96, 0, 254, 7, 0, 100]);
                *b = body;
            },
            "unsupported_super_protocol",
        );
    }
}

#[test]
fn forwarding_requires_derived_class_context() {
    let abc = Abc::parse(FIXTURES[1].to_vec()).unwrap();
    let ctor = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#Forward"))
        .unwrap();
    let error = abcde::decompile(&abc, ctor, &Isa::load().unwrap())
        .err()
        .expect("must reject");
    assert!(
        format!("{error:#}").contains("unsupported_super_context"),
        "{error:#}"
    );
}

#[test]
fn a_second_super_call_constructs_then_throws_before_rebinding_this() {
    let abc = edited(|code, b| {
        code.num_vregs = 2;
        let mut body = b[..12].to_vec();
        body[2] = 2; // original FunctionObject
        body[6] = 4; // uninitialized hidden this
        // First this remains in v0 while a second result is saved in v1.
        body.extend([50, 0, 0, 0, 97, 1, 96, 0, 254, 7, 1, 96, 1, 100]);
        *b = body;
    });
    let result = module::decompile(&abc, RECORD, &Isa::load().unwrap()).unwrap();
    for source in [result.source.clone(), result.simplified_source().unwrap()] {
        let script = format!(
            r#"
const vm=require('node:vm');const assert=require('node:assert/strict');
const c=vm.createContext({{}});
vm.runInContext('let calls=0;globalThis.ForwardBase=class{{constructor(){{calls++}}}}',c);
(async()=>{{const m=new vm.SourceTextModule({source},{{context:c}});await m.link(()=>{{}});await m.evaluate();c.C=m.namespace.Forward;assert.equal(vm.runInContext('let error;try{{new C(1,2)}}catch(e){{error=e.name}};JSON.stringify([calls,error])',c),'[2,"ReferenceError"]')}})().catch(e=>{{console.error(e);process.exitCode=1}});
"#,
            source = serde_json::to_string(&source).unwrap()
        );
        let output = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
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
