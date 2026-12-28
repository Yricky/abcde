"""Synthetic scans exercise privacy, failure transitions and set comparisons."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from compare_modules import compare, digest


class ComparisonTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def fixture(self, name, states, source="same"):
        directory = self.root / name
        (directory / "abc-0").mkdir(parents=True)
        abc = digest("abc")
        quality = directory / "quality.jsonl"
        rows = []
        with quality.open("w", encoding="utf-8") as output:
            for record, reason in states.items():
                if reason:
                    rows.append(dict(record=record, status="recovery_failed", error=reason))
                    continue
                rows.append(dict(record=record, status="emitted"))
                metrics = dict(bytes=len(source), sha256=digest(source), lines=1,
                               data_definitions=0, acc_assignments=0, reflect_apply=0)
                print(json.dumps(dict(abc_sha256=abc, record_sha256=digest(record),
                                      full=metrics, simplified=metrics)), file=output)
        counts = dict(records_total=len(rows), records_scanned=len(rows), ast_validation_failed=0,
                      recovery_failed=sum(bool(v) for v in states.values()))
        counts["emitted"] = len(rows) - counts["recovery_failed"]
        summary = dict(complete=True, input_sha256=digest("package"),
                       output_kind="recovered_arkts_modules",
                       entries=[dict(complete=True, status="scanned", sha256=abc, counts=counts)])
        (directory / "summary.json").write_text(json.dumps(summary), encoding="utf-8")
        (directory / "abc-0/modules.jsonl").write_text(
            "".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
        return directory, quality

    def test_equal_totals_can_hide_a_regression_and_a_changed_failure(self):
        a, qa = self.fixture("old", {
            "private-a": "", "private-b": "class_body at 0x1: unsupported_instruction: getiterator at 0x2",
            "private-c": "lexical_recovery at 0x3: unsupported_capture_initialization: private input",
            "private-d": "",
        })
        b, qb = self.fixture("new", {
            "private-d": "", "private-b": "", "private-a": "unknown message with private data",
            "private-c": "closure_body at 0x3: unsupported_instruction: getiterator at 0x4",
        }, "changed")
        result = compare(a, b, qa, qb)
        self.assertEqual((result["added"], result["lost"], result["retained"]), (1, 1, 1))
        self.assertEqual(result["simplified"]["changed"], 1)
        self.assertEqual(result["full"]["grew"], 1)
        reasons = result["by_first_failure"]
        self.assertEqual(reasons["unsupported_capture_initialization"]["different_failure"], 1)
        self.assertEqual(reasons["unsupported_instruction: getiterator"]["recovered"], 1)
        self.assertEqual(reasons["unsupported_instruction: getiterator"]["newly_exposed"], 1)
        self.assertNotIn("private", json.dumps(result))

    def test_incomplete_duplicate_and_mismatched_inputs_are_rejected(self):
        a, qa = self.fixture("first", {"a": ""})
        b, qb = self.fixture("second", {"a": ""})
        self.assertEqual(compare(a, b, qa, qb)["retained"], 1)
        row = qb.read_text(encoding="utf-8")
        for bad in ["", row + row, row.replace(digest("a"), digest("b"))]:
            qb.write_text(bad, encoding="utf-8")
            with self.assertRaises(ValueError):
                compare(a, b, qa, qb)
        qb.write_text(row, encoding="utf-8")
        metadata = b / "summary.json"
        summary = json.loads(metadata.read_text(encoding="utf-8"))
        for change in [dict(complete=False), dict(input_sha256=digest("different"))]:
            metadata.write_text(json.dumps({**summary, **change}), encoding="utf-8")
            with self.assertRaises(ValueError):
                compare(a, b, qa, qb)


if __name__ == "__main__":
    unittest.main()
