#!/usr/bin/env python3
"""Compare request phases, imports and lazy-read sites through real es2abc.

Usage: lazy_roundtrip.py /path/to/es2abc /path/to/abcde /path/to/lazy_signature /new/output
This verifies compilation and bytecode structure, not Ark VM execution.
"""
import hashlib
import json
from pathlib import Path
import subprocess
import sys

SOURCES = {
    "bindings": """import lazy def, { value, update, unused } from './dep';
import { marker } from './eager';
export function read() { return value; }
export function defaultRead() { return def; }
export function change() { update(); return value; }
export function discard() { value; return 0; }
export function caught() { try { return value; } catch (error) { return error; } }
export async function asyncRead() { return value; }
export class C { read() { return value; } static read() { return value; } }
export const eagerValue = marker;
""",
    "mixed_url": """import lazy { late } from './dual';
import { early } from './dual';
export function read() { return late; }
export const eager = early;
""",
}


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def run(command):
    result = subprocess.run(list(map(str, command)), capture_output=True, text=True)
    if result.returncode:
        raise RuntimeError(f"command failed: {command!r}\n{result.stdout}\n{result.stderr}")
    return result


def main():
    compiler, decompiler, probe, output = map(lambda p: Path(p).resolve(), sys.argv[1:])
    output.mkdir(parents=True, exist_ok=False)
    results = []
    for name, source in SOURCES.items():
        for optimization in (0, 2):
            directory = output / f"{name}-o{optimization}"
            directory.mkdir()
            original = directory / "original.ts"
            original.write_text(source)
            record = "&lazy_roundtrip&1"
            flags = [compiler, "--module", "--merge-abc", "--record-name", record,
                     "--opt-level", str(optimization)]
            compile_command = flags + ["--output", directory / "original.abc", original]
            run(compile_command)
            recovered = directory / "recovered.ts"
            decompile_command = [decompiler, "module", directory / "original.abc", "--record", record,
                                 "--format", "arkts", "--out", recovered, "--ir", directory / "recovered.ir.json"]
            run(decompile_command)
            recompile_command = flags + ["--output", directory / "recovered.abc", recovered]
            run(recompile_command)
            before = json.loads(run([probe, directory / "original.abc", record]).stdout)
            after = json.loads(run([probe, directory / "recovered.abc", record]).stdout)
            assert before == after, (name, optimization, before, after)
            assert "import lazy" in recovered.read_text()
            results.append({"fixture": name, "optimization": optimization, "status": "passed",
                            "compile_command": list(map(str, compile_command)),
                            "decompile_command": list(map(str, decompile_command)),
                            "recompile_command": list(map(str, recompile_command)),
                            "source_sha256": digest(original), "abc_sha256": digest(directory / "original.abc"),
                            "recovered_source_sha256": digest(recovered),
                            "recovered_abc_sha256": digest(directory / "recovered.abc"), "signature": after})
    report = {"compiler": str(compiler), "compiler_sha256": digest(compiler),
              "decompiler_sha256": digest(decompiler), "probe_sha256": digest(probe),
              "ark_vm_execution": False, "results": results}
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"status": "passed", "report": str(output / "report.json")}))


if __name__ == "__main__":
    main()
