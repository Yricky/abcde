use abcde::{
    abc::Abc,
    analysis::{CallKind, Index},
    ir::Expr,
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;

const O2: &[u8] = include_bytes!("fixtures/constructor-spread/o2.abc");
const RECORD: &str = "&constructor_spread&1";

fn run(abc: &Abc) {
    let isa = Isa::load().unwrap();
    let m = module::recover_module(abc, RECORD, &isa).unwrap();
    let index = Index::module(&m).unwrap();
    index.dataflow().unwrap();
    index.values().unwrap();
    let calls = index
        .calls
        .iter()
        .filter(|c| c.invocation.is_some_and(|i| i.opcode == "supercallspread"))
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 3);
    for call in calls {
        assert_eq!(call.kind, CallKind::Construct);
        assert!(matches!(index.expressions[call.callee.0].node, Expr::Super));
        assert!(call.arguments_array.is_some() && call.arguments.is_empty());
    }
    for source in [
        m.emit(ModuleFormat::EcmaScript).unwrap(),
        m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
    ] {
        assert!(source.contains("super(..."));
        let js = r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function run(src) {
    const shared={}, error={}, log=[];
    globalThis.Parent=class {
        constructor(...args) {
            log.push(args);
            if (args[0]==='fail')throw error;
            if (args[0]==='replace')return shared;
            this.target=new.target;
        }
    };
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();
    const {Args,Spread,Select}=m.namespace;
    class Sub extends Spread {}
    assert.equal(Spread.length,0);
    assert.equal(new Sub(1,undefined,3).target,Sub);
    assert.equal(new Spread('replace'),shared);
    assert.equal(new Args(1,2,3,4).count,4);
    assert.equal(new Select('replace'),shared);
    assert.throws(()=>new Select(['fail']),e=>e===error);
    const order=[];
    const a=[1,2];
    a[Symbol.iterator]=function*(){order.push('begin');yield 5;yield 6;order.push('end')};
    assert.equal(new Select(a).target,Select);
    assert.deepEqual(order,['begin','end']);
    a[Symbol.iterator]=()=>{throw error};
    assert.throws(()=>new Select(a),e=>e===error);
    assert.deepEqual(log,[[1,undefined,3],['replace'],[1,2,3,4],['replace'],['fail'],[5,6]]);
}
(async()=>{await run($ORIGINAL);await run($SRC)})().catch(e=>{console.error(e);process.exitCode=1});
"#
        .replace(
            "$ORIGINAL",
            &serde_json::to_string(include_str!("fixtures/constructor-spread/source.js")).unwrap(),
        )
        .replace("$SRC", &serde_json::to_string(&source).unwrap());
        let output = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
            .args(["--experimental-vm-modules", "-e", &js])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{source}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn edit(f: impl FnOnce(&mut Vec<u8>)) -> Abc {
    let mut abc = Abc::parse(O2.to_vec()).unwrap();
    let code = abc
        .methods
        .iter_mut()
        .find(|m| m.name.ends_with("#Spread"))
        .unwrap()
        .code
        .as_mut()
        .unwrap();
    let mut bytes = code.bytes.read().unwrap();
    // Drop the terminal identity rethrow together with its exception table.
    bytes.truncate(code.tries[0].catches[0].handler_pc as usize);
    f(&mut bytes);
    code.tries.clear();
    code.bytes = bytes.into();
    abc
}

#[test]
fn explicit_spread_uses_the_original_constructor_and_iterates_its_arguments() {
    for bytes in [
        include_bytes!("fixtures/constructor-spread/o0.abc").as_slice(),
        O2,
    ] {
        run(&Abc::parse(bytes.to_vec()).unwrap());
    }
    // Older optimizers can feed the rest array directly to supercallspread.
    run(&edit(|b| {
        b[0x1f] = 0;
        b.drain(5..0x1b);
    }));
}

#[test]
fn spread_requires_function_identity_array_provenance_and_receiver_guard() {
    for (offset, value) in [
        (0x1c, 4),
        (0x1c, 1),
        (0x1f, 5),
        (0x1f, 2),
        (0x1f, 6),
        (0x26, 0),
    ] {
        let abc = edit(|b| {
            assert_ne!(b[offset], value);
            b[offset] = value
        });
        let error = module::recover_module(&abc, RECORD, &Isa::load().unwrap())
            .err()
            .unwrap_or_else(|| panic!("accepted {offset:x}"));
        let expected = if offset == 0x1f && value == 6 {
            "unsupported_rest_parameters"
        } else {
            "unsupported_super"
        };
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    }
}
