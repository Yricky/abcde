//! Whole-input regression probe. Only hashes, aggregate counts and sizes
//! leave the process; generated source and original names stay in memory.
use abcde::{
    abc::Abc,
    analysis::Index,
    isa::Isa,
    module::{ModuleFormat, recover_module},
};
use abcde_cli::input;
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::{
    env,
    io::{BufWriter, Write},
    path::Path,
};

fn main() -> Result<()> {
    let path = env::args().nth(1).context("expected path to ABC or HAP")?;
    let path = Path::new(&path);
    let isa = Isa::load()?;
    let mut output = BufWriter::new(std::io::stdout().lock());
    for entry in input::entries(path)? {
        let bytes = input::read(path, &entry)?;
        let digest = input::digest(&bytes);
        let abc = Abc::parse(bytes)?;
        let mut recovered = 0;
        let mut emitted = 0;
        let mut simplified = 0;
        let mut calls = 0;
        let mut property_definitions = 0;
        let mut for_of = 0;
        let mut for_in = 0;
        let mut analyzed = 0;
        let mut def_use_edges = 0;
        let mut origin_modules = 0;
        let mut traced_calls = 0;
        let mut import_calls = 0;
        let mut invocation_sites = 0;
        let mut import_sites = 0;
        let mut mapped_import_calls = 0;
        let mut import_modules = 0;
        let mut evidenced = 0;
        let mut cyclic_calls = 0;
        let mut truncated_calls = 0;
        for class in &abc.classes {
            let Ok(module) = recover_module(&abc, &class.name, &isa) else {
                continue;
            };
            recovered += 1;
            let index = Index::module(&module)?;
            ensure!(
                index.statements.iter().all(|s| s.owner_method.is_some()),
                "missing statement owner"
            );
            calls += index.calls.len();
            let pcs = index
                .calls
                .iter()
                .filter_map(|site| site.invocation.map(|op| (op.method, op.pc)))
                .collect::<Vec<_>>();
            evidenced += pcs.len();
            invocation_sites += pcs
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            property_definitions += index
                .properties
                .iter()
                .filter(|p| p.defined_value.is_some())
                .count();
            for_of += index
                .statements
                .iter()
                .filter(|s| matches!(s.node.kind, abcde::ir::Stmt::ForOf { .. }))
                .count();
            for_in += index
                .statements
                .iter()
                .filter(|s| matches!(s.node.kind, abcde::ir::Stmt::ForIn { .. }))
                .count();
            if let Ok(values) = index.values() {
                let flow = values.dataflow();
                if let Ok(origins) = values.call_origins() {
                    origin_modules += 1;
                    traced_calls += origins.len();
                    let mut imports = std::collections::BTreeSet::new();
                    for (call, site) in origins.into_iter().zip(&index.calls) {
                        use abcde::analysis::values::Root;
                        if call.callee.origins.iter().any(|o| o.root == Root::Import) {
                            import_calls += 1;
                            if let Some(op) = site.invocation {
                                mapped_import_calls += 1;
                                imports.insert((op.method, op.pc));
                            }
                        }
                        cyclic_calls += usize::from(call.callee.cycle);
                        truncated_calls += usize::from(call.callee.truncated);
                    }
                    import_sites += imports.len();
                    import_modules += usize::from(!imports.is_empty());
                }
                analyzed += 1;
                def_use_edges += flow.definitions.iter().map(|d| d.uses.len()).sum::<usize>();
            }
            let Ok(full) = module.emit(ModuleFormat::ArkTs) else {
                continue;
            };
            emitted += 1;
            let Ok(readable) = module.simplified_source(ModuleFormat::ArkTs) else {
                continue;
            };
            simplified += 1;
            let metrics = |s: &str| {
                json!({
                    "sha256":input::digest(s.as_bytes()), "bytes":s.len(), "lines":s.lines().count(),
                    "acc_assignments":s.matches("__abc_acc = ").count(),
                    "data_definitions":s.matches("Object.defineProperty(").count() + s.matches("Object[\"defineProperty\"](").count(),
                    "reflect_apply":s.matches("Reflect.apply(").count() + s.matches("Reflect[\"apply\"](").count()
                })
            };
            writeln!(
                output,
                "{}",
                json!({
                    "abc_sha256":digest, "record_sha256":input::digest(class.name.as_bytes()),
                    "full":metrics(&full), "simplified":metrics(&readable)
                })
            )?;
        }
        eprintln!(
            "{}",
            json!({
                "abc_sha256":digest,"records":abc.classes.len(),"indexed":recovered,
                "flow_analyzed":analyzed,"def_use_edges":def_use_edges,
                "call_origin_modules":origin_modules, "traced_calls":traced_calls,
                "callees_with_import_origin":import_calls, "cyclic_callees":cyclic_calls,
                "truncated_callees":truncated_calls,
                "ir_data_definitions":property_definitions,"ir_for_of":for_of,"ir_for_in":for_in,
                "calls_with_invocation":evidenced,"distinct_invocations":invocation_sites,
                "mapped_import_callees":mapped_import_calls,"distinct_import_invocations":import_sites,
                "modules_with_import_invocations":import_modules,
                "ir_calls":calls,"emitted":emitted,"simplified":simplified
            })
        );
    }
    output.flush()?;
    Ok(())
}
