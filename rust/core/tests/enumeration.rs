use abcde::{
    abc::Abc,
    analysis::{BindingKind, Index},
    ir::{CatchClause, Expr, Function, FunctionFlavor, Statement, Stmt},
    isa::Isa,
    module::{self, ModuleFormat},
};
use std::process::Command;
const O0: &[u8] = include_bytes!("fixtures/enumeration/o0.abc");
const O2: &[u8] = include_bytes!("fixtures/enumeration/o2.abc");

#[test]
fn for_in_preserves_prototypes_deletions_getters_and_proxy_observations() {
    let isa = Isa::load().unwrap();
    for bytes in [O0, O2] {
        let abc = Abc::parse(bytes.to_vec()).unwrap();
        let m = module::recover_module(&abc, "&enumeration&1", &isa).unwrap();
        let index = Index::module(&m).unwrap();
        let flow = index.dataflow().unwrap();
        let mut loops = 0;
        for (i, s) in index.statements.iter().enumerate() {
            if matches!(s.node.kind, Stmt::ForIn { .. }) {
                loops += 1;
                assert_eq!(flow.control.edges[i].normal.len(), 2);
                let code = abc
                    .method(s.owner_method.unwrap())
                    .unwrap()
                    .code
                    .as_ref()
                    .unwrap()
                    .decode(&isa)
                    .unwrap();
                for op in ["getpropiterator", "getnextpropname"] {
                    assert!(
                        code.iter()
                            .any(|x| x.name == op && s.offsets.contains(&x.offset))
                    );
                }
            }
        }
        assert_eq!(loops, 4);
        assert_eq!(
            index
                .bindings
                .iter()
                .filter(|b| b.kind == BindingKind::Iteration)
                .count(),
            4
        );
        for source in [
            m.emit(ModuleFormat::EcmaScript).unwrap(),
            m.simplified_source(ModuleFormat::EcmaScript).unwrap(),
        ] {
            assert_eq!(source.matches("for (const ").count(), 4);
            assert_eq!(source.matches(" in ").count(), 4);
            let script=r#"
const vm=require('node:vm'),assert=require('node:assert/strict');
async function load(src){
    const m=new vm.SourceTextModule(src);await m.link(()=>assert.fail());await m.evaluate();return m.namespace;
}
function observe(api,mode){
    const log=[], marker={}, proto={inherited:1,shadowed:2}, obj=Object.create(proto);
    Object.assign(obj,{5:'five',2:'two',a:1,b:2,[Symbol()]:3});
    Object.defineProperty(obj,'shadowed',{value:5,enumerable:false});
    Object.defineProperty(obj,'late',{get(){log.push('get');return 44},enumerable:true});
    Object.defineProperty(obj,Symbol.iterator,{get(){assert.fail('iterator acquired')}});
    const input=new Proxy(obj,{
        ownKeys(target){log.push('keys');if(mode==='keys')throw marker;return Reflect.ownKeys(target)},
        getOwnPropertyDescriptor(target,key){
            log.push('desc:'+String(key));if(mode==='desc')throw marker;
            return Reflect.getOwnPropertyDescriptor(target,key)
        }
    });
    try{
        if(mode==='own')return [log,api.own(input,{})];
        if(mode==='early')return [log,api.contains(input,'2')];
        if(mode==='repeat'){api.repeat(input,(key,i)=>log.push([key,i]));return log}
        api.keys(input,key=>{
            log.push(key);
            if(mode==='delete')delete obj.b;
            if(mode==='visit')throw marker;
        });
        return log;
    }catch(e){assert.equal(e,marker);log.push('error');return log}
}
(async()=>{
    const a=await load($ORIGINAL),b=await load($SOURCE);
    for(const mode of ['normal','keys','desc','own','early','repeat','delete','visit'])
        assert.deepEqual(observe(b,mode),observe(a,mode),mode);
    for(const input of [null,undefined,'ab',false,{},Object.create({foo:1})]){
        const log=[];b.keys(input,k=>log.push(k));const expected=[];
        for (const k in input)expected.push(k);assert.deepEqual(log,expected);
    }
})().catch(e=>{console.error(e);process.exitCode=1});
"#.replace("$ORIGINAL",&serde_json::to_string(include_str!("fixtures/enumeration/source.js")).unwrap())
  .replace("$SOURCE",&serde_json::to_string(&source).unwrap());
            let out = Command::new(std::env::var_os("ABCDE_NODE").unwrap_or_else(|| "node".into()))
                .args(["--experimental-vm-modules", "-e", &script])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{source}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn corrupted_enumerator_aliases_rethrow_and_external_entries_are_rejected() {
    let isa = Isa::load().unwrap();
    let abc = Abc::parse(O2.to_vec()).unwrap();
    let method = abc
        .methods
        .iter()
        .find(|m| m.name.ends_with("#keys"))
        .unwrap();
    for (pc, operand, value) in [
        (0x06, 0, 0x18 - 0x06), // bypass the step
        (0x0a, 0, 1),           // replace the pending error
        (0x0e, 0, 0),           // step on the wrong iterator
        (0x10, 0, 1),           // clobber iterator
        (0x13, 1, 1),           // compare the iterator
        (0x1a, 1, 1),           // pass the iterator itself to user code
        (0x1d, 0, 0x10 - 0x1d), // jump inside the test
    ] {
        let mut code = method.code.as_ref().unwrap().decode(&isa).unwrap();
        code.iter_mut().find(|i| i.offset == pc).unwrap().operands[operand].value = value;
        assert!(
            abcde::decompile_decoded(&abc, method, &code).is_err(),
            "accepted {pc:x}"
        );
    }
}

#[test]
fn enumeration_return_has_no_iterator_close_edge() {
    for for_of in [false, true] {
        let stmt = Statement::synthetic;
        let body = vec![stmt(Stmt::Return(None))];
        let binding = "key".into();
        let object = Expr::name("input");
        let iteration = if for_of {
            Stmt::ForOf {
                body,
                binding,
                iterable: object,
            }
        } else {
            Stmt::ForIn {
                body,
                binding,
                object,
            }
        };
        let f = Function {
            flavor: FunctionFlavor::Sync,
            has_rest: false,
            name: "f".into(),
            params: vec!["input".into()],
            body: vec![stmt(Stmt::Try {
                body: vec![stmt(iteration)],
                catch: Some(CatchClause {
                    binding: "err".into(),
                    body: vec![stmt(Stmt::Return(None))],
                }),
                finally: vec![],
            })],
        };
        let index = Index::function(&f, &[]).unwrap();
        let flow = index.dataflow().unwrap();
        assert_eq!(flow.control.edges[1].exceptional.len(), 1);
        assert_eq!(flow.control.edges[2].exceptional.len(), usize::from(for_of));
    }
}
