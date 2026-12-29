//! On-demand projection of generic IR facts. Only show evidence tied to a
//! real invocation PC. Helper calls introduced by source lowering are omitted.
use crate::{OpContext, Result, WorkspaceError};
use abcde::{abc::Abc, analysis::Index, isa::Isa};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(crate) fn collect(abc: &Abc, isa: &Isa, record: &str, ctx: &dyn OpContext) -> Result<Value> {
    if !abc.classes.iter().any(|c| c.name == record) {
        return Err(WorkspaceError::new("not_found", "record not found"));
    }
    let module = abcde::module::recover_module(abc, record, isa)?;
    ctx.check()?;
    let index = Index::module(&module)?;
    let values = index.values()?;
    ctx.check()?;
    let calls = values.call_origins()?;
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cyclic = 0;
    let mut truncated = 0;
    let mut unmapped = 0;
    let mut limited = false;
    let mut budget = 4_000_000usize;
    // Summary counters share one population and unit: callsites that have
    // at least one import origin (the same population represented by items).
    // `cyclic`/`truncated` count such callsites with cycle/truncated callee
    // traces; `unmapped` counts such callsites that cannot yield a concrete
    // import call row (missing invocation PC or no import slot identity).
    'sites: for (site, call) in index.calls.iter().zip(calls) {
        ctx.check()?;
        let trace = call.callee;
        if !trace
            .origins
            .iter()
            .any(|origin| origin.root == abcde::analysis::values::Root::Import)
        {
            continue;
        }
        cyclic += usize::from(trace.cycle);
        truncated += usize::from(trace.truncated);
        let Some(invocation) = site.invocation else {
            unmapped += 1;
            continue;
        };
        let (method, pc) = (invocation.method, invocation.pc);
        let alternatives = trace.origins.len();
        let mut has_mapped_slot = false;
        for origin in trace.origins {
            if origin.root != abcde::analysis::values::Root::Import {
                continue;
            }
            let Some(import_index) = origin
                .binding
                .and_then(|b| index.bindings[b.0].import_index)
            else {
                continue;
            };
            has_mapped_slot = true;
            let path = origin.path.iter().map(|s| s.name).collect::<Vec<_>>();
            if !seen.insert((method, pc, import_index, path.clone())) {
                continue;
            }
            let cost = 192
                + path
                    .iter()
                    .map(|key| key.map_or(4, str::len) + 4)
                    .sum::<usize>();
            let Some(remaining) = budget.checked_sub(cost) else {
                limited = true;
                break 'sites;
            };
            budget = remaining;
            rows.push(json!({
                "method":method, "pc":pc, "opcode":invocation.opcode, "kind":site.kind,
                "argument_count":site.argument_count(),
                "import_index":import_index, "path":path,
                "alternatives":alternatives, "cycle":trace.cycle, "truncated":trace.truncated,
            }));
        }
        if !has_mapped_slot {
            unmapped += 1;
        }
    }
    ctx.check()?;
    Ok(json!({
        "items":rows,"total":rows.len(),"imports":module.lowered.imports,
        "cyclic":cyclic,"truncated":truncated,"unmapped":unmapped,"limited":limited
    }))
}
