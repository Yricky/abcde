#!/usr/bin/env python3
"""Join full ArkTS module and method scans to measure the size of affected records.

Counts describe all methods owned by records in each group.
Only aggregate data and known diagnostic codes are emitted.
"""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re

from compare_methods import method_rows, scan as method_scan
from compare_modules import module_rows, module_summary, require


# Do not turn arbitrary diagnostic text (including application identifiers)
# into output keys. Keep unknown diagnostics in the aggregate.
KNOWN = set("""
ast_validation_failed closure_expansion_limit incompatible_lexical_stack invalid_control_flow
missing_module_initializer module_dataflow_limit uninitialized_module_export
unproven_local_module_tdz unproven_own_property_receiver unreachable_lexical_region
unsupported_async_protocol unsupported_capture_initialization unsupported_closure_kind
unsupported_concurrent_protocol unsupported_concurrent_requests unsupported_derived_control_flow
unsupported_dynamic_import_specifier unsupported_exception_region unsupported_internal_value
unsupported_iterator_protocol unsupported_loop_capture unsupported_module_completion
unsupported_module_kind unsupported_object_method_name unsupported_rest_parameters
unsupported_sendable_class unsupported_shared_module unsupported_super_key
unsupported_super_protocol unsupported_super_receiver unverified_namespace_module
""".split())
ISA = Path(__file__).resolve().parents[2] / "core/resources/isa-24.json"
KNOWN.update("unsupported_instruction: " + op["sig"].split()[0]
             for group in json.loads(ISA.read_text(encoding="utf-8"))["groups"]
             for op in group["instructions"])


def group(reason):
    reason = re.sub(r"^(?:(?:class_body|closure_body): )+", "", reason)
    if reason == "orphaned backward iterator exit":
        return "orphaned_backward_iterator_exit"
    if "unpaired UTF-16" in reason:
        return "unpaired_utf16_surrogate"
    return reason if reason in KNOWN else "other"


def totals():
    return Counter(records=0, methods=0, methods_with_code=0, bytecode_bytes=0,
                   standalone_methods=0, standalone_non_entry_methods=0,
                   records_with_standalone_non_entry=0)


def impact(modules, methods):
    summary = module_summary(modules)
    source, fmt, entries = method_scan(methods)
    require(source == summary["input_sha256"] and fmt == "arkts",
            "expected ArkTS method scan of the same input")
    owners = {(e["entry"], e["sha256"]) for e in summary["entries"]}
    require(len(entries) == len(summary["entries"]) and
            owners == {(name, entry[0]) for name, entry in entries.items()}, "different ABC entries")
    recovered, failed, no_code = totals(), totals(), totals()
    groups = defaultdict(totals)
    for i, abc in enumerate(summary["entries"]):
        rows = {}
        for row, reason in module_rows(modules, i, abc):
            name = row["record"]
            require(name not in rows, "duplicate record")
            rows[name] = (reason, row["has_code"], row["has_entry_code"], Counter(records=1))
        offsets = set()
        for offset, method in method_rows(entries[abc["entry"]], fmt):
            require(offset not in offsets, "duplicate method offset")
            offsets.add(offset)
            require(method["class"] in rows, "unknown method owner")
            stats = rows[method["class"]][3]
            stats["methods"] += 1
            size = method["code_size"]
            require((size is None and method["status"] == "no_code") or
                    (type(size) is int and size >= 0 and method["status"] != "no_code"),
                    "inconsistent method code size")
            entry = method["name"] == "func_main_0"
            stats["entry_names"] += int(entry)
            if size is None:
                continue
            stats["methods_with_code"] += 1
            stats["entry_bodies"] += int(entry)
            stats["bytecode_bytes"] += size
            emitted = method["status"] == "emitted"
            stats["standalone_methods"] += int(emitted)
            stats["standalone_non_entry_methods"] += int(emitted and not entry)
        for reason, code, entry, stats in rows.values():
            entry_names = stats.pop("entry_names", 0)
            entry_bodies = stats.pop("entry_bodies", 0)
            unique_entry = entry_names == entry_bodies == 1
            require(code == bool(stats["methods_with_code"]) and entry == unique_entry,
                    "method ownership disagrees with module code flags")
            stats["records_with_standalone_non_entry"] = int(stats["standalone_non_entry_methods"] > 0)
            if not code:
                no_code.update(stats)
            elif reason is None:
                recovered.update(stats)
            else:
                failed.update(stats)
                groups[group(reason)].update(stats)
    return dict(recovered_modules=recovered, failed_modules=failed, records_without_code=no_code,
                by_first_failure=dict(sorted(groups.items(), key=lambda pair: (-pair[1]["methods"], pair[0]))))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("modules", type=Path)
    parser.add_argument("methods", type=Path)
    args = parser.parse_args()
    try:
        result = impact(args.modules, args.methods)
    except (ValueError, KeyError, TypeError, OSError, AttributeError):
        parser.error("expected consistent, complete ArkTS scans with module code flags")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
