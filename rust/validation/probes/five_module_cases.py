#!/usr/bin/env python3
"""Recover the five reported failures and compile complete emitted modules.

Usage: five_module_cases.py <baseline modules.jsonl> <abcde> <input.abc> <es2abc> <new-output>
The baseline identifies exact records. This never executes private application code.
"""
import hashlib
import json
from pathlib import Path
import subprocess
import sys

NEEDLES = [
    "0x7ddc32", "0x7dda3b", "0xefe857", "0x7dd1cd",
    "unproven protected opcode definegettersetterbyvalue at 0x37",
]


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    baseline, decompiler, abc, compiler, output = (Path(p).resolve() for p in sys.argv[1:])
    output.mkdir(parents=True, exist_ok=False)
    rows = [json.loads(line) for line in baseline.read_text().splitlines()]
    results = []
    for index, needle in enumerate(NEEDLES, 1):
        before = next(row for row in rows if needle in row.get("error", ""))
        source = output / f"case-{index}.ts"
        ir = output / f"case-{index}.ir.json"
        command = [str(decompiler), "module", str(abc), "--record", before["record"],
                   "--format", "arkts", "--out", str(source), "--ir", str(ir)]
        process = subprocess.run(command, capture_output=True, text=True, timeout=120)
        row = {"case": index, "record": before["record"], "previous_error": before["error"],
               "decompile_command": command, "status": "emitted" if process.returncode == 0 else "failed"}
        if process.returncode:
            row["error"] = (process.stdout + process.stderr).strip()
        else:
            row["source_sha256"] = digest(source)
            row["ir_sha256"] = digest(ir)
            metadata = json.loads(ir.read_text())
            row["async_origins"] = metadata.get("async_origins", [])
            rebuilt = output / f"case-{index}.abc"
            command = [str(compiler), "--module", "--merge-abc", "--record-name", before["record"],
                       "--output", str(rebuilt), str(source)]
            process = subprocess.run(command, capture_output=True, text=True, timeout=120)
            row["compile_command"] = command
            row["compiler_status"] = "passed" if process.returncode == 0 and rebuilt.is_file() else "failed"
            if row["compiler_status"] == "passed":
                row["rebuilt_abc_sha256"] = digest(rebuilt)
            else:
                row["compiler_error"] = (process.stdout + process.stderr).strip()
        results.append(row)
        print(json.dumps({"case": index, "status": row["status"],
                          "compiler_status": row.get("compiler_status")}), flush=True)
    report = {"abc_sha256": digest(abc), "decompiler_sha256": digest(decompiler),
              "compiler_sha256": digest(compiler), "ark_vm_execution": False, "results": results}
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    if any(row.get("compiler_status") != "passed" for row in results):
        sys.exit(1)


if __name__ == "__main__":
    main()
