"""Method scan regression tests with synthetic inputs only."""
from collections import Counter
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from compare_methods import STATUSES, compare
from compare_modules import digest


LAZY = "ast_validation_failed: statement origins [1]: unsupported_lazy_module_requests"


class MethodComparisonTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def fixture(self, name, entries, fmt="arkts", lazy=0):
        root = self.root / name
        summary = dict(schema=2, complete=True, method_format=fmt, input_sha256=digest("input"),
                       output_kind="arkts_method_fragments" if fmt == "arkts" else "method_fragments",
                       entries=[])
        for i, (entry, items) in enumerate(entries):
            path = root / f"abc-{i}"
            path.mkdir(parents=True)
            counts = Counter()
            with (path / "methods.jsonl").open("w", encoding="utf-8") as out:
                for offset, status, error in items:
                    row = dict(name="private-method", offset=hex(offset), status=status)
                    if status == "emitted":
                        row["source_format"] = fmt
                    if error:
                        row["error"] = error
                    counts[status] += 1
                    print(json.dumps(row), file=out)
            metrics = {key: counts[key] for key in STATUSES}
            metrics.update(methods_total=len(items), methods_scanned=len(items),
                           decoded=len(items) - counts["no_code"] - counts["decode_failed"],
                           emitted_with_lazy_imports=lazy)
            summary["entries"].append(dict(entry=entry, sha256=digest(entry), status="scanned",
                                           complete=True, counts=metrics))
        (root / "summary.json").write_text(json.dumps(summary), encoding="utf-8")
        return root

    def run_cli(self, a, b, flag):
        return subprocess.run([sys.executable, "-B", str(Path(__file__).with_name("compare_methods.py")),
                               str(a), str(b), flag], capture_output=True, text=True)

    def test_reordered_abc_entries_and_equal_totals_can_hide_loss(self):
        ok = (1, "emitted", "")
        failed = (1, "lowering_failed", "private reason")
        a = self.fixture("a", [("private-a", [ok]), ("private-b", [failed, (2, "no_code", "")])])
        b = self.fixture("b", [("private-b", [(2, "decode_failed", "private bytes"), ok]),
                               ("private-a", [failed])])
        p = self.run_cli(a, b, "--require-no-loss")
        self.assertEqual(p.returncode, 1)
        self.assertNotIn("private", p.stdout + p.stderr)
        self.assertNotIn("0x", p.stdout)
        result = json.loads(p.stdout)
        self.assertEqual((result["added"], result["lost"], result["changed_failures"]), (1, 1, 1))
        self.assertEqual(result["methods"], 3)

    def test_compare_formats(self):
        old = [(1, "ast_validation_failed", LAZY), (2, "emitted", ""),
               (3, "lowering_failed", "private reason")]
        new = [(1, "emitted", ""), *old[1:]]
        a = self.fixture("a", [("", old)], "esm")
        b = self.fixture("b", [("", new)], lazy=1)
        result = compare(a, b)
        self.assertTrue(result["only_lazy_additions"])
        self.assertEqual((result["added_from_lazy"], result["retained"], result["unchanged_failures"]),
                         (1, 1, 1))
        self.assertEqual(self.run_cli(a, b, "--require-lazy-only").returncode, 0)
        for i, (items, lazy) in enumerate([(new, 0), (old, 0), (new[:2] + [(3, "emitted", "")], 1),
                                          (new[:2] + [(3, "lowering_failed", "changed")], 1)]):
            with self.subTest(i=i):
                bad = self.fixture(f"bad{i}", [("", items)], lazy=lazy)
                self.assertFalse(compare(a, bad)["only_lazy_additions"])
        self.assertEqual(self.run_cli(a, bad, "--require-lazy-only").returncode, 1)

    def test_legacy_esm_scan_and_private_malformed_row(self):
        items = [("", [(1, "emitted", "")])]
        a, b = self.fixture("old", items, "esm"), self.fixture("new", items)
        path = a / "summary.json"
        report = json.loads(path.read_text(encoding="utf-8"))
        report.pop("method_format")
        report["entries"][0]["counts"].pop("emitted_with_lazy_imports")
        path.write_text(json.dumps(report), encoding="utf-8")
        listing = a / "abc-0/methods.jsonl"
        row = json.loads(listing.read_text(encoding="utf-8"))
        row.pop("source_format")
        listing.write_text(json.dumps(row), encoding="utf-8")
        self.assertEqual(compare(a, b)["retained"], 1)
        listing.write_text("private invalid row", encoding="utf-8")
        bad = self.run_cli(a, b, "--require-no-loss")
        self.assertEqual(bad.returncode, 2)
        self.assertNotIn("private", bad.stderr + bad.stdout)

    def test_reject_mismatched_or_duplicate_offsets_and_entries(self):
        item = (1, "emitted", "")
        a = self.fixture("a", [("", [item])])
        for i, entries in enumerate([[("", [item, item])], [("", [(2, "emitted", "")])],
                                     [("", [])], [("", [item]), ("", [item])], [("other", [item])]]):
            with self.subTest(i=i):
                b = self.fixture(f"b{i}", entries)
                with self.assertRaises(ValueError):
                    compare(a, b)
                with self.assertRaises(ValueError):
                    compare(b, a)

    def test_incomplete_and_inconsistent_reports_are_rejected(self):
        items = [("", [(1, "emitted", "")])]
        a, b = self.fixture("a", items), self.fixture("b", items)
        path = b / "summary.json"
        saved = path.read_text(encoding="utf-8")
        for target, key, value in [("root", "input_sha256", digest("other")),
                                   ("entry", "sha256", digest("other")), ("root", "complete", False),
                                   ("entry", "complete", False), ("counts", "emitted", 0),
                                   ("counts", "methods_scanned", 0), ("counts", "decoded", 0)]:
            with self.subTest(key=key):
                report = json.loads(saved)
                entry = report["entries"][0]
                {"root": report, "entry": entry, "counts": entry["counts"]}[target][key] = value
                path.write_text(json.dumps(report), encoding="utf-8")
                with self.assertRaises(ValueError):
                    compare(a, b)


if __name__ == "__main__":
    unittest.main()
