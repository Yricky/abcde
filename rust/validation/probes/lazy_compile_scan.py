#!/usr/bin/env python3
"""Compile every emitted Ark module in a scan with the real es2abc compiler.

Usage: lazy_compile_scan.py /path/to/es2abc /scan/directory /new/output
No recovered application source is copied into the repository. Compilation
checks syntax/bytecode generation; it does not link dependencies or run Ark VM.
"""
from concurrent.futures import ThreadPoolExecutor, as_completed
import hashlib
import json
from pathlib import Path
import subprocess
import sys


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    compiler, scan, output = (Path(p).resolve() for p in sys.argv[1:])
    output.mkdir(parents=True, exist_ok=False)
    rows = []
    for listing in sorted(scan.glob("abc-*/modules.jsonl")):
        for line in listing.read_text().splitlines():
            row = json.loads(line)
            if row["status"] == "emitted":
                rows.append((listing.parent / row["source_file"], row))

    def compile_one(item):
        source, row = item
        abc = output / (source.parent.name + "-" + source.stem + ".abc")
        command = [str(compiler), "--module", "--merge-abc", "--record-name", row["record"],
                   "--output", str(abc), str(source)]
        try:
            result = subprocess.run(command, capture_output=True, text=True, timeout=60)
            success = result.returncode == 0 and abc.is_file()
            error = None if success else (result.stdout + result.stderr)[:4000]
        except subprocess.TimeoutExpired:
            success, error = False, "compiler timeout after 60 seconds"
        record = {"record": row["record"], "source": str(source),
                  "source_sha256": digest(source), "lazy": "Lazy" in row["request_phases"],
                  "status": "passed" if success else "failed"}
        if success:
            record["abc_sha256"] = digest(abc)
        else:
            record["error"] = error
        return record

    results = []
    with ThreadPoolExecutor(max_workers=8) as pool:
        for future in as_completed([pool.submit(compile_one, item) for item in rows]):
            results.append(future.result())
            if len(results) % 500 == 0:
                print(json.dumps({"compiled": len(results), "total": len(rows)}), flush=True)
    results.sort(key=lambda row: row["source"])
    summary = {"total": len(results),
               "passed": sum(r["status"] == "passed" for r in results),
               "failed": sum(r["status"] == "failed" for r in results),
               "lazy_passed": sum(r["status"] == "passed" and r["lazy"] for r in results),
               "lazy_failed": sum(r["status"] == "failed" and r["lazy"] for r in results)}
    report = {"compiler": str(compiler), "compiler_sha256": digest(compiler),
              "flags": ["--module", "--merge-abc", "--record-name", "<record>", "--output", "<output.abc>", "<source.ts>"],
              "ark_vm_execution": False, "summary": summary, "results": results}
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(summary), flush=True)
    if summary["failed"]:
        sys.exit(1)


if __name__ == "__main__":
    main()
