use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O0: &[u8] = include_bytes!("fixtures/iterator-layout/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/iterator-layout/o2.abc");

#[test]
fn physical_layout_preserves_sibling_branches_inner_loops_and_handler_joins() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&iterator_layout&1", &isa).unwrap();
        Index::module(&m).unwrap().dataflow().unwrap();
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(source.matches("for (const ").count(), 5);
            assert!(source.contains("while ("), "{source}");
            let script = format!(
                r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function load(src){{
    const m=new vm.SourceTextModule(src);
    await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}}
function run(m){{
    const log=[], error={{}},cleanup={{}};
    function* outer(){{try{{yield 'a';yield 'b'}}finally{{log.push('outer')}}}}
    for (const where of ['ok','keys','visit','closing','getter']) {{
        const keys=group=>{{
            if(where==='keys')throw error;
            return {{
                [Symbol.iterator](){{return this}},
                i:0,next(){{return {{done:this.i++>0,value:group+'!'}}}},
                get return(){{
                    log.push('lookup'); if(where==='getter')throw cleanup;
                    return ()=>{{log.push('inner');if(where==='closing')throw cleanup;return {{}}}}
                }}
            }}
        }};
        const call=()=>m.groups(outer(),keys,(group,key)=>{{log.push(group,key);if(where!=='ok')throw error}});
        if(where==='ok')call();else assert.throws(call,e=>e===error);
    }}
    for(const use of [true,false]){{
        const out=m.optional(use,outer(),v=>log.push(v),()=>log.push('other'),()=>{{log.push('after');return 42}});
        assert.equal(out,42);
    }}
    m.repeat([{{count:0}},{{count:3}},{{count:1}}],(x,i)=>log.push([x.count,i]));
    function* repeat(){{try{{yield {{count:2}}}}finally{{log.push('repeat-close')}}}}
    assert.throws(()=>m.repeat(repeat(),()=>{{throw error}}),e=>e===error);
    m.ignore(outer(),v=>{{log.push(v);throw error}});
    m.ignore({{[Symbol.iterator](){{throw error}}}},()=>assert.fail());
    return log;
}}
(async()=>assert.deepEqual(run(await load({})),run(await load({}))))()
    .catch(e=>{{console.error(e);process.exitCode=1}});
"#,
                serde_json::to_string(&source).unwrap(),
                serde_json::to_string(include_str!("fixtures/iterator-layout/source.js")).unwrap()
            );
            let output =
                Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                    .args(["--experimental-vm-modules", "-e", &script])
                    .output()
                    .unwrap();
            assert!(
                output.status.success(),
                "{}\n{source}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn unsafe_snapshot_join_and_cross_loop_jump_are_rejected() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    for (name, pc, operand, value) in [
        ("groups", 0x9f, 0, 0xb3 - 0x9f),
        ("groups", 0x99, 0, 0x9b - 0x99),
        ("groups", 0xa7, 1, 11),
        ("repeat", 0x55, 0, 0x1c - 0x55),
        ("optional", 0x06, 0, 0x4a - 0x06),
        ("ignore", 0x3a, 0, 0x47 - 0x3a),
    ] {
        let m = abc
            .methods
            .iter()
            .find(|m| m.name.ends_with(&format!("#{name}")))
            .unwrap();
        let mut ins = m.code.as_ref().unwrap().decode(&isa).unwrap();
        ins.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, m, &ins).is_err(),
            "accepted {name} {pc:x}"
        );
    }
}
