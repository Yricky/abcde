#!/usr/bin/env python3
"""Generate and validate the bundled ABC ISA schema for Rust (`isa-*.json`).

This replaces the retired Kotlin Gradle `prepareIsaResource` task for Rust-only
maintenance. It never downloads an unpinned `master` branch silently in `--check`
mode and never writes unvalidated content into `rust/core/resources/`.

Examples:
  # Validate the committed bundled schema (offline, CI-friendly):
  python3 -B rust/tools/update_isa.py --check

  # Convert a pinned upstream isa.yaml from a local checkout:
  python3 -B rust/tools/update_isa.py --input /path/to/isa/isa.yaml

  # Fetch from a pinned commit URL and verify content digest, then write:
  python3 -B rust/tools/update_isa.py \
    --url https://raw.githubusercontent.com/openharmony/arkcompiler_runtime_core/<commit>/isa/isa.yaml \
    --sha256 <expected-yaml-sha256>

  # Verify a specific YAML source reproduces the committed JSON byte-for-byte:
  python3 -B rust/tools/update_isa.py --input /path/to/isa.yaml --check

Requires Python 3.10+ and PyYAML (`python3 -m pip install pyyaml`).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

import yaml

DEFAULT_OUTPUT = Path(__file__).resolve().parents[1] / "core" / "resources" / "isa-24.json"
VALID_WIDTHS = {4, 8, 16, 32, 64}


def die(message: str) -> "NoReturn":  # type: ignore[valid-type]
    raise SystemExit(f"update_isa: error: {message}")


def require(cond: bool, message: str) -> None:
    if not cond:
        die(message)


def is_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def load_bytes(path: Path | None, url: str | None, expected_sha256: str | None) -> tuple[bytes, str]:
    if path is not None:
        try:
            raw = path.read_bytes()
        except OSError as exc:
            die(f"cannot read {path}: {exc}")
        source = str(path)
    elif url is not None:
        req = urllib.request.Request(url, headers={"User-Agent": "abcde-update-isa"})
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                status = getattr(resp, "status", 200)
                if status != 200:
                    die(f"HTTP {status} fetching {url}")
                raw = resp.read()
        except (urllib.error.URLError, OSError) as exc:
            die(f"failed to fetch {url}: {exc}")
        source = url
        lowered = url.lower()
        if ("/master/" in lowered or "/main/" in lowered) and expected_sha256 is None:
            print(
                "update_isa: warning: fetching an unpinned branch URL without --sha256; "
                "prefer a commit-pinned URL for reproducible schema upgrades",
                file=sys.stderr,
            )
    else:
        return b"", ""

    if expected_sha256 is not None:
        actual = hashlib.sha256(raw).hexdigest()
        require(
            actual.lower() == expected_sha256.lower(),
            f"sha256 mismatch for {source}: expected {expected_sha256}, got {actual}",
        )
    return raw, source


def validate_format(name: str, fmt: str, args: list[str], opcode_count: int) -> None:
    parts = iter(fmt.split("_"))
    operands = 0
    for part in parts:
        if part in ("pref", "op"):
            continue
        if part == "none":
            continue
        width_str = next(parts, None)
        require(width_str is not None, f"{name}: missing operand width after {part!r} in {fmt!r}")
        require(width_str.isdigit() and int(width_str) in VALID_WIDTHS, f"{name}: bad width {width_str!r} in {fmt!r}")
        require(operands < len(args), f"{name}: missing operand signature for {part!r} in {fmt!r} (sig args={args})")
        sig = args[operands]
        if part.startswith("v"):
            pass
        elif part.startswith("id"):
            require(sig in ("string_id", "method_id", "literalarray_id"), f"{name}: unknown ID kind {sig!r}")
        elif part.startswith("imm"):
            subtype = sig.split(":")[1][:1] if len(sig.split(":")) > 1 else ""
            require(subtype in ("i", "u", "f"), f"{name}: unknown immediate kind {sig!r}")
        else:
            die(f"{name}: unknown format component {part!r} in {fmt!r}")
        operands += 1


def validate_schema(doc: Any) -> tuple[int, int]:
    require(isinstance(doc, dict), f"ISA YAML root must be a mapping, got {type(doc).__name__} (not HTML or a scalar)")

    version = doc.get("version")
    require(isinstance(version, str) and bool(version.strip()), "ISA schema requires non-empty string 'version'")

    prefixes = doc.get("prefixes")
    require(isinstance(prefixes, list) and prefixes, "ISA schema requires non-empty 'prefixes' list")
    prefix_codes: dict[str, int] = {}
    used_prefix_codes: set[int] = set()
    for p in prefixes:
        require(isinstance(p, dict), "each entry in 'prefixes' must be a mapping")
        name, code = p.get("name"), p.get("opcode_idx")
        require(isinstance(name, str) and bool(name), "prefix entry needs non-empty string 'name'")
        require(is_int(code) and 0 <= code <= 0xFF, f"prefix {name!r} opcode_idx must be in 0..=255")
        require(name not in prefix_codes, f"duplicate prefix name {name!r}")
        require(code not in used_prefix_codes, f"duplicate prefix opcode_idx {code}")
        prefix_codes[name] = code
        used_prefix_codes.add(code)

    groups = doc.get("groups")
    require(isinstance(groups, list) and groups, "ISA schema requires non-empty 'groups' list")

    seen_keys: set[int] = set()
    inst_count = 0
    for gi, group in enumerate(groups):
        require(isinstance(group, dict), f"group[{gi}] must be a mapping")
        insts = group.get("instructions")
        require(isinstance(insts, list) and insts, f"group[{gi}] must have non-empty 'instructions'")
        for ii, inst in enumerate(insts):
            ctx = f"group[{gi}].instructions[{ii}]"
            require(isinstance(inst, dict), f"{ctx} must be a mapping")
            sig, opcodes, fmts, acc = inst.get("sig"), inst.get("opcode_idx"), inst.get("format"), inst.get("acc")
            require(isinstance(sig, str) and sig.split(), f"{ctx} missing instruction sig")
            name = sig.split()[0]
            sig_args = [s.rstrip(",") for s in sig.split()[1:]]
            require(isinstance(opcodes, list) and opcodes and all(is_int(o) and 0 <= o <= 0xFF for o in opcodes),
                    f"{name}: opcode_idx must be non-empty byte list")
            require(isinstance(fmts, list) and fmts and all(isinstance(f, str) for f in fmts),
                    f"{name}: format must be non-empty string list")
            require(len(opcodes) == len(fmts), f"{name}: opcode/format mismatch ({len(opcodes)} vs {len(fmts)})")
            require(isinstance(acc, str), f"{name}: missing string 'acc' effect")

            prefix_name = inst.get("prefix")
            if prefix_name is not None:
                require(isinstance(prefix_name, str) and prefix_name in prefix_codes,
                        f"{name}: unknown prefix {prefix_name!r}")

            for op, fmt in zip(opcodes, fmts):
                key = op if prefix_name is None else (prefix_codes[prefix_name] << 8) | op
                require(key not in seen_keys, f"{name}: duplicate opcode encoding key {key:#x}")
                seen_keys.add(key)
                validate_format(name, fmt, sig_args, len(opcodes))
            inst_count += 1
    return inst_count, len(seen_keys)


def to_canonical_bytes(doc: Any) -> bytes:
    # Matches the formatting of the committed isa-24.json byte-for-byte:
    # UTF-8, preserved key order, 2-space indent, no trailing newline.
    return json.dumps(doc, ensure_ascii=False, indent=2).encode("utf-8")


def parse_source(raw: bytes, source: str) -> Any:
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as exc:
        die(f"{source} is not valid UTF-8: {exc}")
    try:
        doc = yaml.safe_load(text)
    except yaml.YAMLError as exc:
        die(f"{source} is not valid YAML: {exc}")
    inst_count, key_count = validate_schema(doc)
    print(f"validated {source}: version={doc['version']}, instructions={inst_count}, encodings={key_count}")
    return doc


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    src = parser.add_mutually_exclusive_group()
    src.add_argument("--input", type=Path, help="local path to upstream isa.yaml")
    src.add_argument("--url", help="commit-pinned URL to upstream isa.yaml")
    parser.add_argument("--sha256", help="expected SHA-256 of the downloaded or read YAML bytes")
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT,
                        help=f"target schema JSON path (default: {DEFAULT_OUTPUT})")
    parser.add_argument("--check", action="store_true",
                        help="do not write files; verify schema validity, canonical formatting, and source reproducibility")
    args = parser.parse_args()

    require(not (args.sha256 and args.input is None and args.url is None), "--sha256 requires --input or --url")

    if args.input is not None or args.url is not None:
        raw, source = load_bytes(args.input, args.url, args.sha256)
        doc = parse_source(raw, source)
        canonical = to_canonical_bytes(doc)
        target_doc = doc
    else:
        require(args.output.exists(), f"target file does not exist: {args.output}")
        existing_raw = args.output.read_bytes()
        try:
            target_doc = json.loads(existing_raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            die(f"{args.output} is not valid UTF-8 JSON: {exc}")
        validate_schema(target_doc)
        canonical = to_canonical_bytes(target_doc)
        source = str(args.output)
        raw = b""

    if args.check:
        if args.input is not None or args.url is not None:
            existing = args.output.read_bytes() if args.output.exists() else b""
            require(
                existing == canonical,
                f"{args.output} does not match conversion of {source} byte-for-byte "
                f"(committed {len(existing)} bytes vs generated {len(canonical)} bytes)",
            )
            print(f"OK: {args.output} matches {source} byte-for-byte")
        else:
            existing = args.output.read_bytes()
            require(
                existing == canonical,
                f"{args.output} is valid JSON but not in canonical pretty-print format; "
                f"re-run without --check to normalize",
            )
            print(f"OK: {args.output} schema valid and canonically formatted ({len(canonical)} bytes)")
        return 0

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_bytes(canonical)
    digest = hashlib.sha256(canonical).hexdigest()
    print(f"wrote {args.output} ({len(canonical)} bytes, version={target_doc['version']}, sha256={digest})")
    print("next steps: run cargo test/clippy for Rust decoding and browse tests, and check IR/source recovery samples.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
