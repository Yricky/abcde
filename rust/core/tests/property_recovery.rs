mod common;
use abcde::{abc::Abc, cfg::Graph, isa::Isa};
use common::{decompile, execute, fixture};
use std::process::Command;

const SOURCE: &str = include_str!("fixtures/property-recovery/source.ts");
const FIXTURES: [&[u8]; 2] = [
    include_bytes!("fixtures/property-recovery/O0.abc"),
    include_bytes!("fixtures/property-recovery/O2.abc"),
];

#[test]
fn real_compiler_properties_match_source_at_o0_and_o2() {
    for (bytes, readable) in FIXTURES
        .into_iter()
        .flat_map(|bytes| [(bytes, false), (bytes, true)])
    {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let isa = Isa::load().unwrap();
        let mut generated = String::new();
        let mut functions = vec![];
        for name in ["fresh", "protectedFresh", "accessors", "named"] {
            let method = abc
                .methods
                .iter()
                .find(|m| m.name.ends_with(&format!("#{name}")))
                .unwrap();
            let mut result =
                abcde::decompile(&abc, method, &isa).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            if readable {
                result.source = abcde::emit::emit_with_imports(
                    &abcde::simplify::function(&result.lowered.function),
                    &result.lowered.imports,
                )
                .unwrap();
            }
            generated.push_str(&result.source);
            functions.push(format!("{name}: {}", result.lowered.function.name));
        }
        generated.push_str(&format!("\nreturn {{{}}};", functions.join(",")));
        let source =
            SOURCE.replace("export ", "") + "\nreturn {fresh,protectedFresh,accessors,named};";
        let script = format!(
            r#"
const assert=require('node:assert/strict');
const original=new Function({source})(), generated=new Function({generated})();
function descriptor(o,key) {{
 const d=Object.getOwnPropertyDescriptor(o,key);
 return {{enumerable:d.enumerable,configurable:d.configurable,
  get:d.get && [d.get.name,d.get.length,Object.getOwnPropertyDescriptor(d.get,'name')],
  set:d.set && [d.set.name,d.set.length,Object.getOwnPropertyDescriptor(d.set,'name')]}};
}}
for(const f of [original,generated]) {{
 let calls=0;
 const input={{get value(){{calls++;return 29}}}};
 assert.deepEqual(f.fresh(input),[29]);
 assert.deepEqual(f.protectedFresh(input),[29]); assert.equal(calls,2);
 const failure={{failure:1}};
 assert.equal(f.protectedFresh({{get value(){{throw failure}}}}),failure);
 assert.throws(()=>f.fresh({{get value(){{throw failure}}}}),e=>e===failure);
}}
for(const key of ['field','__proto__',17,Symbol('field'),Symbol(),Symbol('')]) {{
 const a=original.accessors(key),b=generated.accessors(key);
 assert.deepEqual(descriptor(b,key),descriptor(a,key));
 for(const o of [a,b]) {{
  o[key]=71; assert.equal(o[key],71);
  const d=Object.getOwnPropertyDescriptor(o,key);
  assert.throws(()=>Reflect.construct(d.get,[]),TypeError);
  assert.throws(()=>Reflect.construct(d.set,[]),TypeError);
  assert.equal(Object.hasOwn(d.get,'prototype'),false);
  assert.equal(Object.hasOwn(d.set,'prototype'),false);
 }}
}}
for(const failAt of [0,1,2]) {{
 const observe=f=>{{let count=0; const sentinel={{failure:1}};
  const key={{[Symbol.toPrimitive](hint){{assert.equal(hint,'string');if(++count===failAt)throw sentinel;return 'field'}}}};
  const value=f.accessors(key);return [count,value===sentinel,value===sentinel?null:descriptor(value,'field')];}};
 assert.deepEqual(observe(generated),observe(original));
}}
const a=original.named(),b=generated.named();
for(const [x,y] of [[a,b],[a.prototype,b.prototype]]) {{
 assert.deepEqual(descriptor(y,'field'),descriptor(x,'field'));
 x.field=83;y.field=83;assert.equal(x.field,y.field);
}}
// Runtime descriptors must never consult inherited get/set fields.
Object.defineProperty(Object.prototype,'get',{{get(){{throw Error('inherited get')}},configurable:true}});
try {{ assert.equal(generated.accessors('field').field,undefined); }} finally {{ delete Object.prototype.get; }}
"#,
            source = serde_json::to_string(&source).unwrap(),
            generated = serde_json::to_string(&generated).unwrap()
        );
        let output = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
            .args(["-e", &script])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{generated}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn unrelated_getters_preserve_fresh_array_and_register_aliases() {
    // createemptyarray -> v0; mov v0 -> v1; arg0 getter -> ACC; stownbyindex v1.
    let result = decompile(
        &[
            5, 0, 97, 0, 68, 1, 96, 5, 66, 0, 0, 0, 121, 0, 1, 0, 0, 96, 1, 100,
        ],
        2,
        4,
        &["value"],
    );
    execute(
        &result,
        "let n=0; const input={get value(){n++;return 47}};assert.deepEqual($FN(input),[47]);assert.equal(n,1);",
    );
}

fn property_error(code: &[u8], locals: u32, args: u32) -> String {
    let abc = Abc::parse(fixture(code, locals, args, &["value"], false)).unwrap();
    let method = &abc.methods[0];
    let instructions = method
        .code
        .as_ref()
        .unwrap()
        .decode(&Isa::load().unwrap())
        .unwrap();
    let graph = Graph::build(&instructions).unwrap();
    abcde::properties::recover(&abc, method, &instructions, &graph)
        .err()
        .map(|e| format!("{e:#}"))
        .unwrap_or_default()
}

#[test]
fn aliases_nested_stores_calls_and_lexical_captures_invalidate_freshness() {
    for code in [
        // Store v0 into v1, then try another own store into escaped v0.
        vec![
            4, 97, 0, 4, 97, 1, 96, 0, 122, 0, 0, 0, 1, 2, 121, 0, 0, 0, 0, 100,
        ],
        // Alias v1 escapes through an ordinary property store.
        vec![
            4, 97, 0, 68, 1, 96, 1, 67, 0, 0, 0, 5, 2, 121, 0, 0, 0, 0, 100,
        ],
        // An alias is stored in a lexical slot, which a closure may expose.
        vec![4, 97, 0, 68, 1, 96, 1, 61, 0, 2, 121, 0, 0, 0, 0, 100],
        // Passing the allocation as a call argument may freeze/redefine it.
        vec![4, 97, 0, 96, 5, 42, 0, 0, 2, 121, 0, 0, 0, 0, 100],
        // ToPropertyKey on the receiver can invoke a hook with the fresh object as this.
        vec![4, 97, 0, 96, 5, 120, 0, 0, 0, 100],
        // Reading the fresh receiver can invoke an inherited getter with it as this.
        vec![4, 97, 0, 66, 0, 0, 0, 121, 0, 0, 0, 0, 100],
    ] {
        assert!(
            property_error(&code, 2, 4).contains("unproven_own_property_receiver"),
            "{code:?}"
        );
    }
}

#[test]
fn unknown_accessor_receivers_functions_and_flags_are_rejected() {
    let isa = Isa::load().unwrap();
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#accessors"))
            .unwrap();
        let original = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let index = original
            .iter()
            .position(|i| i.name == "definegettersetterbyvalue")
            .unwrap();
        let arg = i64::from(method.code.as_ref().unwrap().num_vregs + 3);
        for operand in [0, 2, 3] {
            let mut changed = original.clone();
            changed[index].operands[operand].value = arg;
            let graph = Graph::build(&changed).unwrap();
            assert!(abcde::properties::recover(&abc, method, &changed, &graph).is_err());
        }
        let mut changed = original.clone();
        changed[index - 1].name = "ldnull".into();
        let graph = Graph::build(&changed).unwrap();
        assert!(
            abcde::properties::recover(&abc, method, &changed, &graph)
                .err()
                .map(|e| format!("{e:#}"))
                .unwrap()
                .contains("unproven_accessor_name_flag")
        );
    }
}

#[test]
fn absent_accessors_use_data_descriptor_and_return_receiver_in_acc() {
    // Both absent creates a default data property and ACC is the receiver,
    // replacing the false name flag.
    let result = decompile(&[4, 97, 0, 0, 97, 1, 3, 188, 0, 5, 1, 1, 100], 2, 4, &[]);
    execute(
        &result,
        r#"
        let count=0;
        const key=Symbol('field');
        const object=$FN({[Symbol.toPrimitive](hint){count++;assert.equal(hint,'string');return key}});
        assert.equal(count,1);
        assert.deepEqual(Object.getOwnPropertyDescriptor(object,key),{
            value:undefined,writable:true,enumerable:true,configurable:true
        });
    "#,
    );
}

#[test]
fn exception_handler_cannot_inherit_success_path_allocations() {
    // The getter may throw before the own store. The handler must not inherit
    // the normal-path proof even if it is adjacent in instruction order.
    let bytes = [
        5, 0, 97, 0, 96, 4, 66, 0, 0, 0, 121, 0, 0, 0, 0, 100, 121, 0, 0, 0, 0, 100,
    ];
    let abc = Abc::parse(common::fixture_with_tries(
        &bytes,
        1,
        4,
        &["value"],
        &[(0, 16, 0, 16, 6)],
    ))
    .unwrap();
    let method = &abc.methods[0];
    let instructions = method
        .code
        .as_ref()
        .unwrap()
        .decode(&Isa::load().unwrap())
        .unwrap();
    let layout =
        abcde::exception::ExceptionLayout::new(method.code.as_ref().unwrap(), &instructions)
            .unwrap();
    let graph = Graph::build_with_layout(&instructions, &layout).unwrap();
    let error = abcde::properties::recover(&abc, method, &instructions, &graph)
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("unproven_own_property_receiver"),
        "{error:#}"
    );
}

#[test]
fn own_store_does_not_replace_a_known_accessor_descriptor() {
    let isa = Isa::load().unwrap();
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#named"))
            .unwrap();
        let original = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let index = original
            .iter()
            .position(|i| i.name == "definegettersetterbyvalue")
            .unwrap();
        let mut changed = original[..=index].to_vec();
        let receiver = changed[index].operand(0).unwrap();
        let key = changed[index].operand(1).unwrap();
        let mut suffix = isa.decode(&[120, 0, 0, 0, 100]).unwrap();
        suffix[0].operands[1].value = receiver;
        suffix[0].operands[2].value = key;
        let pc = changed[index].offset + changed[index].size;
        for i in &mut suffix {
            i.offset += pc;
        }
        changed.extend(suffix);
        let graph = Graph::build(&changed).unwrap();
        let error = abcde::properties::recover(&abc, method, &changed, &graph)
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("unproven_own_property_receiver"),
            "{error:#}"
        );
    }
}

#[test]
fn class_static_prototype_accessor_throws() {
    let isa = Isa::load().unwrap();
    for bytes in FIXTURES {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let method = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with("#named"))
            .unwrap();
        let mut instructions = method.code.as_ref().unwrap().decode(&isa).unwrap();
        let prototype = instructions
            .iter()
            .find(|i| i.name == "ldobjbyname")
            .unwrap()
            .operands
            .iter()
            .find(|o| o.kind == abcde::isa::OperandKind::StringId)
            .unwrap()
            .value;
        for i in instructions.iter_mut().filter(|i| i.name == "lda.str") {
            i.operands[0].value = prototype;
        }
        let result = abcde::decompile_decoded_with_isa(&abc, method, &instructions, &isa).unwrap();
        execute(&result, "assert.throws(()=>$FN(),TypeError);");
    }
}

#[test]
fn accessor_definition_ignores_false_define_result_after_key_coercion() {
    // An arbitrary callback may freeze the proven ordinary object. Accessor
    // lowering must use DefineOwnProperty's boolean result, not OrThrow.
    let result = decompile(
        &[4, 97, 0, 96, 5, 42, 0, 0, 0, 97, 1, 3, 188, 0, 6, 1, 1, 100],
        2,
        5,
        &[],
    );
    execute(
        &result,
        r#"
        let target,count=0;
        const key={[Symbol.toPrimitive](hint){count++;assert.equal(hint,'string');return 'field'}};
        const object=$FN(o=>{target=o;Object.freeze(o)},key);
        assert.equal(object,target);assert.equal(count,1);
        assert.equal(Object.isFrozen(object),true);
        assert.equal(Object.hasOwn(object,'field'),false);
        const failure={failure:1};
        assert.throws(()=>$FN(Object.freeze,{[Symbol.toPrimitive](){throw failure}}),e=>e===failure);
    "#,
    );
}
