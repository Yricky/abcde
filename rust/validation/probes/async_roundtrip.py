#!/usr/bin/env python3
"""Compile real ABC files, recover complete ESM, and compare Node behavior.

Usage: async_roundtrip.py /path/to/es2abc /path/to/abcde /new/output/directory
No Gradle or Ark runtime is required. Node comparisons are source-vs-source,
not a differential execution against Ark VM.
"""
import hashlib
import json
from pathlib import Path
import subprocess
import sys


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def main():
    compiler, decompiler, output = map(lambda p: Path(p).resolve(), sys.argv[1:])
    output.mkdir(parents=True, exist_ok=False)
    source = Path(__file__).with_name("async_roundtrip.js").resolve()
    harness = source.with_suffix(".cjs")
    results = []
    for optimization in (0, 2):
        abc = output / f"o{optimization}.abc"
        recovered = abc.with_suffix(".mjs")
        compile_command = [str(compiler), "--module", "--merge-abc", "--record-name",
                           "&async_roundtrip&1", "--opt-level", str(optimization),
                           "--dump-assembly", "--output", str(abc), str(source)]
        assembly = subprocess.run(compile_command, check=True, capture_output=True, text=True)
        abc.with_suffix(".assembly.txt").write_text(assembly.stdout + assembly.stderr)
        decompile_command = [str(decompiler), "module", str(abc), "--record",
                             "&async_roundtrip&1", "--out", str(recovered),
                             "--ir", str(abc.with_suffix(".ir.json"))]
        subprocess.run(decompile_command, check=True, capture_output=True, text=True)
        execution = subprocess.run(["node", "--experimental-vm-modules", str(harness),
                                    str(source), str(recovered)],
                                   check=True, capture_output=True, text=True)
        sidecar = json.loads(abc.with_suffix(".ir.json").read_text())
        results.append({"optimization": optimization, "compile_command": compile_command,
                        "decompile_command": decompile_command, "abc_sha256": digest(abc),
                        "abc_version": list(abc.read_bytes()[12:16]),
                        "recovered_sha256": digest(recovered),
                        "async_origins": sidecar["async_origins"],
                        "execution": json.loads(execution.stdout)})
    report = {"compiler": str(compiler), "compiler_sha256": digest(compiler),
              "decompiler": str(decompiler), "decompiler_sha256": digest(decompiler),
              "source": str(source), "source_sha256": digest(source),
              "node_version": subprocess.check_output(["node", "--version"], text=True).strip(),
              "ark_vm_differential": False, "results": results}
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"status": "passed", "report": str(output / "report.json")}))


if __name__ == "__main__":
    main()
