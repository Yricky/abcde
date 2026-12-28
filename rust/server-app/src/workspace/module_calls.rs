//! On-demand projection of generic IR facts. Only show evidence tied to a
//! real invocation PC. Helper calls introduced by source lowering are omitted.
use super::*;
use abcde::analysis::{CallKind, Index, values::Root};
use std::collections::BTreeSet;

fn invocation(name: &str) -> Option<CallKind> {
    match name.strip_prefix("wide.").unwrap_or(name) {
        "callarg0" | "callarg1" | "callargs2" | "callargs3" | "callrange" => Some(CallKind::Call),
        "callthis0" | "callthis1" | "callthis2" | "callthis3" | "callthisrange" | "apply" => {
            Some(CallKind::ExplicitReceiver)
        }
        "newobjrange" | "newobjapply" => Some(CallKind::Construct),
        _ => None,
    }
}

pub(super) fn collect(abc: &Abc, isa: &Isa, record: &str, ctx: &Context) -> Result<Value> {
    if !abc.classes.iter().any(|c| c.name == record) {
        return Err(WorkspaceError::new("not_found", "record not found"));
    }
    let module = abcde::module::recover_module(abc, record, isa)?;
    ctx.check()?;
    let index = Index::module(&module)?;
    let values = index.values()?;
    ctx.check()?;
    let calls = values.call_origins()?;
    let mut operations = HashMap::<u32, BTreeMap<u32, (CallKind, String)>>::new();
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cyclic = 0;
    let mut truncated = 0;
    let mut unmapped = 0;
    let mut limited = false;
    let mut budget = 4_000_000usize;
    'sites: for (site, call) in index.calls.iter().zip(calls) {
        ctx.check()?;
        let trace = call.callee;
        cyclic += usize::from(trace.cycle);
        truncated += usize::from(trace.truncated);
        if !trace
            .origins
            .iter()
            .any(|origin| origin.root == Root::Import)
        {
            continue;
        }
        let stmt = &index.statements[index.expressions[call.expression.0].statement.0];
        let Some(method) = stmt.owner_method else {
            unmapped += 1;
            continue;
        };
        if let std::collections::hash_map::Entry::Vacant(entry) = operations.entry(method) {
            let Some(code) = abc.method(method).and_then(|m| m.code.as_ref()) else {
                unmapped += 1;
                continue;
            };
            let map = code
                .decode(isa)?
                .into_iter()
                .filter_map(|op| invocation(&op.name).map(|kind| (op.offset, (kind, op.name))))
                .collect();
            entry.insert(map);
        }
        let mut matching = stmt.offsets.iter().filter_map(|pc| {
            let (kind, opcode) = operations[&method].get(pc)?;
            (*kind == site.kind).then_some((*pc, opcode))
        });
        let Some((pc, opcode)) = matching.next().filter(|_| matching.next().is_none()) else {
            unmapped += 1;
            continue;
        };
        let alternatives = trace.origins.len();
        for origin in trace.origins {
            if origin.root != Root::Import {
                continue;
            }
            let Some(import_index) = origin
                .binding
                .and_then(|b| index.bindings[b.0].import_index)
            else {
                unmapped += 1;
                continue;
            };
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
                "method":method, "pc":pc, "opcode":opcode, "kind":site.kind,
                "argument_count":site.arguments_array.is_none().then_some(site.arguments.len()),
                "import_index":import_index, "path":path,
                "alternatives":alternatives, "cycle":trace.cycle, "truncated":trace.truncated,
            }));
        }
    }
    ctx.check()?;
    Ok(json!({
        "items":rows,"total":rows.len(),"imports":module.lowered.imports,
        "cyclic":cyclic,"truncated":truncated,"unmapped":unmapped,"limited":limited
    }))
}
