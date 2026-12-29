#!/usr/bin/env python3
"""Compare two complete ArkTS scans and their module_quality JSONL files.

The JSON report excludes record names, source, paths and diagnostic messages.
Use --require-no-loss to fail the command if a previously emitted module is lost.
"""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re


def require(value, reason):
    if not value:
        raise ValueError(reason)


def digest(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def failure_key(message: str) -> str:
    """Mirror failure_key in rust/cli/src/main.rs 1:1 (pure string operations).

    Unwraps closure_body/class_body wrappers while preserving their prefixes
    (deduplicating repeated same-body prefixes), unwraps lexical_analysis,
    lexical_recovery and invalid_literal_buffer wrappers transparently, and
    otherwise keeps the prefix before ':' or the whole message verbatim.
    """
    for body in ("closure_body", "class_body"):
        if message.startswith(body + " at "):
            _, sep, cause = message.partition(": ")
            if sep:
                key = failure_key(cause)
                return key if key.startswith(body + ": ") else f"{body}: {key}"
    for marker in ("lexical_analysis at ", "lexical_recovery at ",
                   "invalid_literal_buffer at "):
        if message.startswith(marker):
            _, sep, cause = message.partition(": ")
            if sep:
                return failure_key(cause)
    if message.startswith("unsupported_instruction: "):
        return message.split(" at ", 1)[0]
    prefix, sep, _ = message.partition(":")
    if sep:
        return prefix
    return message


def category(message: str) -> str:
    """Backward-compatible alias for failure_key (matches CLI keys 1:1)."""
    return failure_key(message)


def module_summary(directory):
    summary = json.loads((directory / "summary.json").read_text(encoding="utf-8"))
    require(summary.get("complete") and summary.get("output_kind") == "recovered_arkts_modules",
            "expected a complete scan-modules --format arkts report")
    require(re.fullmatch('[a-f0-9]{64}', summary['input_sha256']), 'invalid input SHA-256')
    require(summary["entries"], "empty ABC listing")
    return summary


def module_rows(directory, i, abc):
    require(abc.get("complete") and abc.get("status") == "scanned", "unscanned ABC")
    require(re.fullmatch("[a-f0-9]{64}", abc["sha256"]), "invalid ABC SHA-256")
    expected = abc["counts"]
    # Older scans carry neither the summary counters nor the row flags.
    with_code = "records_with_code" in expected or "records_with_entry_code" in expected
    code_rows = entry_rows = 0
    counts = Counter()
    with (directory / f"abc-{i}" / "modules.jsonl").open(encoding="utf-8") as listing:
        for row in map(json.loads, listing):
            status = row["status"]
            require(status in ("emitted", "recovery_failed", "ast_validation_failed"),
                    "unknown module status")
            if with_code or "has_code" in row or "has_entry_code" in row:
                code, entry = row.get("has_code"), row.get("has_entry_code")
                require(with_code and type(code) is bool and type(entry) is bool
                        and (not entry or code) and (status != "emitted" or entry),
                        "invalid module code flags")
                code_rows += code
                entry_rows += entry
            counts[status] += 1
            yield row, None if status == "emitted" else failure_key(row["error"])
    if with_code:
        require(all(type(expected.get(key)) is int and expected[key] == value for key, value in
                    (("records_with_code", code_rows), ("records_with_entry_code", entry_rows))),
                "module code counts do not match the listing")
    require(sum(counts.values()) == expected["records_total"] == expected["records_scanned"]
            and all(counts[key] == expected[key] for key in
                    ("emitted", "recovery_failed", "ast_validation_failed")),
            "module listing does not match its summary")


def scan(directory):
    summary = module_summary(directory)
    records = {}
    for i, abc in enumerate(summary["entries"]):
        for row, reason in module_rows(directory, i, abc):
            key = abc["sha256"], digest(row["record"])
            require(key not in records, "ambiguous duplicate ABC/record identity")
            records[key] = reason
    require(records, "empty module listing")
    return summary["input_sha256"], records


def quality(path, records):
    rows = {}
    with path.open(encoding="utf-8") as listing:
        for row in map(json.loads, listing):
            key = row["abc_sha256"], row["record_sha256"]
            require(key not in rows, "duplicate module_quality identity")
            for mode in ("full", "simplified"):
                require(set(row[mode]) == {"sha256", "bytes", "lines", "acc_assignments",
                                          "data_definitions", "reflect_apply"}
                        and re.fullmatch("[0-9a-f]{64}", row[mode]["sha256"])
                        and all(type(value) is int and value >= 0
                                for field, value in row[mode].items() if field != "sha256"),
                        "invalid module_quality metrics")
            rows[key] = row
    require(rows.keys() == {k for k, reason in records.items() if reason is None},
            "module_quality identities differ from emitted records")
    return rows


def metrics(rows, keys, mode):
    counts = Counter()
    for key in keys:
        counts.update({k: v for k, v in rows[key][mode].items() if k != "sha256"})
    return dict(counts)


def compare(before, after, old_quality, new_quality):
    old_sha, previous = scan(before)
    new_sha, current = scan(after)
    require(old_sha == new_sha and previous.keys() == current.keys(),
            "different input or ABC/record identities")
    old = quality(old_quality, previous)
    new = quality(new_quality, current)
    common = old.keys() & new.keys()
    reasons = Counter(v for v in previous.values() if v is not None)
    remaining = Counter(v for v in current.values() if v is not None)
    added = Counter(previous[k] for k in new.keys() - old.keys())
    same = Counter(v for k, v in previous.items() if v is not None and current[k] == v)
    result = {
        "input_sha256": old_sha, "records": len(current),
        "previous": len(old), "current": len(new), "retained": len(common),
        "added": len(new) - len(common), "lost": len(old) - len(common),
        "by_first_failure": {
            key: {
                "previous": reasons[key], "recovered": added[key],
                "same_reason": same[key], "different_failure": reasons[key] - added[key] - same[key],
                "newly_exposed": remaining[key] - same[key], "current": remaining[key],
            }
            for key in sorted(reasons.keys() | remaining.keys())
        },
    }
    for mode in ("full", "simplified"):
        result[mode] = {
            "changed": sum(old[k][mode]["sha256"] != new[k][mode]["sha256"] for k in common),
            "grew": sum(old[k][mode]["bytes"] < new[k][mode]["bytes"] for k in common),
            "retained_before": metrics(old, common, mode),
            "retained_after": metrics(new, common, mode),
            "all_current": metrics(new, new, mode),
        }
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("old_quality", type=Path)
    parser.add_argument("new_quality", type=Path)
    parser.add_argument("--require-no-loss", action="store_true")
    args = parser.parse_args()
    try:
        result = compare(args.before, args.after, args.old_quality, args.new_quality)
    except (ValueError, KeyError, TypeError, OSError) as error:
        parser.error(str(error) if type(error) is ValueError else "missing or malformed report input")
    print(json.dumps(result, ensure_ascii=False, indent=2))
    if args.require_no_loss and result["lost"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
