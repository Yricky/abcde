#!/usr/bin/env python3
"""Compare two full abcde scan reports without printing method names or errors."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re

from compare_modules import digest, require


STATUSES = ("no_code", "decode_failed", "lowering_failed", "ast_validation_failed", "emitted")
FORMATS = {"method_fragments": "esm", "arkts_method_fragments": "arkts"}


def scan(directory):
    report = json.loads((directory / "summary.json").read_text(encoding="utf-8"))
    fmt = FORMATS.get(report["output_kind"])
    require(report["schema"] == 2 and report["complete"] is True and fmt
            and report.get("method_format", "esm") == fmt, "expected a complete method scan")
    require(re.fullmatch("[0-9a-f]{64}", report["input_sha256"]), "invalid input SHA-256")
    entries = {}
    for i, abc in enumerate(report["entries"]):
        require(abc["complete"] is True and abc["status"] == "scanned", "unscanned ABC")
        require(re.fullmatch("[0-9a-f]{64}", abc["sha256"]), "invalid ABC SHA-256")
        name = abc["entry"]
        require(isinstance(name, str) and name not in entries, "invalid or duplicate ABC entry")
        entries[name] = (abc["sha256"], abc["counts"], directory / f"abc-{i}" / "methods.jsonl")
    require(entries, "empty ABC listing")
    return report["input_sha256"], fmt, entries


def method_rows(entry, fmt):
    _, expected, path = entry
    counts = Counter()
    with path.open(encoding="utf-8") as listing:
        for row in map(json.loads, listing):
            require(re.fullmatch("0x[0-9a-f]{1,8}", row["offset"]), "invalid method offset")
            status = row["status"]
            require(status in STATUSES, "unknown method status")
            counts[status] += 1
            if status == "emitted":
                # Schema 2 predates --format and originally supported only ESM.
                require(row.get("source_format", "esm") == fmt, "unexpected source format")
            elif status != "no_code":
                error = row["error"]
                require(isinstance(error, str) and error, "invalid failure diagnostic")
            yield int(row["offset"], 16), row
    total = sum(counts.values())
    fields = (*STATUSES, "methods_total", "methods_scanned", "decoded")
    require(all(type(expected[key]) is int and expected[key] >= 0 for key in fields)
            and total == expected["methods_total"] == expected["methods_scanned"]
            and total == expected["decoded"] + counts["no_code"] + counts["decode_failed"]
            and all(counts[key] == expected[key] for key in STATUSES),
            "method listing does not match its summary")


def methods(entry, fmt):
    for offset, row in method_rows(entry, fmt):
        status = row["status"]
        error = row.get("error", "")
        lazy = (status == "ast_validation_failed"
                and error.endswith(": unsupported_lazy_module_requests"))
        yield offset, (status, digest(error) if error else None, lazy)


def compare(before, after):
    old_sha, old_fmt, previous = scan(before)
    new_sha, new_fmt, current = scan(after)
    require(old_sha == new_sha and previous.keys() == current.keys(), "different input or ABC entries")
    result = dict(before_format=old_fmt, after_format=new_fmt, methods=0, retained=0, added=0,
                  lost=0, unchanged_failures=0, changed_failures=0, added_from_lazy=0)
    lazy_only = old_fmt == "esm" and new_fmt == "arkts"
    for name, old in previous.items():
        new = current[name]
        require(old[0] == new[0], "different ABC content")
        # Keep only one ABC's offsets, statuses and diagnostic hashes in memory.
        remaining = {}
        for offset, item in methods(old, old_fmt):
            require(offset not in remaining, "duplicate method offset")
            remaining[offset] = item
        lazy_failures = sum(item[2] for item in remaining.values())
        lazy_added = 0
        for offset, item in methods(new, new_fmt):
            prior = remaining.pop(offset, None)
            require(prior is not None, "unknown or duplicate method offset")
            result["methods"] += 1
            if prior[0] == "emitted":
                result["retained" if item[0] == "emitted" else "lost"] += 1
            elif item[0] == "emitted":
                result["added"] += 1
                lazy_added += int(prior[2])
            else:
                result["unchanged_failures" if prior == item else "changed_failures"] += 1
        require(not remaining, "missing method offsets")
        result["added_from_lazy"] += lazy_added
        lazy_only &= lazy_failures == lazy_added == new[1].get("emitted_with_lazy_imports")
    result["only_lazy_additions"] = (
        lazy_only and result["added"] == result["added_from_lazy"]
        and not result["lost"] and not result["changed_failures"]
    )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--require-no-loss", action="store_true")
    parser.add_argument("--require-lazy-only", action="store_true",
                        help="require ArkTS to resolve every ESM lazy-import error and nothing else")
    args = parser.parse_args()
    try:
        result = compare(args.before, args.after)
    except (ValueError, KeyError, TypeError, OSError, AttributeError) as error:
        parser.error(str(error) if type(error) is ValueError else "missing or malformed report input")
    print(json.dumps(result, indent=2))
    if ((args.require_no_loss and result["lost"])
            or (args.require_lazy_only and not result["only_lazy_additions"])):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
