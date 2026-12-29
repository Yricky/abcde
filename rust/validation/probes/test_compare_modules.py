"""Synthetic scans exercise privacy, failure transitions and set comparisons."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from compare_modules import category, compare, digest, failure_key, scan


def golden_cases():
    path = Path(__file__).resolve().parent / "failure_key_cases.json"
    return json.loads(path.read_text(encoding="utf-8"))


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
            "private-d": "", "private-b": "", "private-a": "unknown failure detail",
            "private-c": "closure_body at 0x3: unsupported_instruction: getiterator at 0x4",
        }, "changed")
        result = compare(a, b, qa, qb)
        self.assertEqual((result["added"], result["lost"], result["retained"]), (1, 1, 1))
        self.assertEqual(result["simplified"]["changed"], 1)
        self.assertEqual(result["full"]["grew"], 1)
        reasons = result["by_first_failure"]
        self.assertEqual(reasons["unsupported_capture_initialization"]["different_failure"], 1)
        self.assertEqual(reasons["class_body: unsupported_instruction: getiterator"]["recovered"], 1)
        self.assertEqual(reasons["closure_body: unsupported_instruction: getiterator"]["newly_exposed"], 1)
        self.assertNotIn("unsupported_instruction: getiterator", reasons)
        self.assertNotIn("private", json.dumps(result))
        self.assertNotIn("0x", json.dumps(result))

    def test_failure_key_matches_shared_golden_vectors(self):
        cases = golden_cases()
        self.assertGreaterEqual(len(cases), 30)
        self.assertEqual(len({case["error"] for case in cases}), len(cases))
        for case in cases:
            with self.subTest(error=case["error"]):
                self.assertEqual(failure_key(case["error"]), case["key"])
                self.assertEqual(category(case["error"]), case["key"])
        keys = {case["key"] for case in cases}
        self.assertTrue(any(key.startswith("closure_body:") for key in keys))
        self.assertTrue(any(key.startswith("class_body:") for key in keys))
        self.assertTrue(any(key.startswith("unsupported_instruction:") for key in keys))
        self.assertIn("JavaScript parse error", keys)
        self.assertIn("orphaned backward iterator exit", keys)
        self.assertIn("", keys)
        self.assertNotIn("other", keys)
        # The three exact unit-test vectors in rust/cli/src/main.rs report_tests.
        by_error = {case["error"]: case["key"] for case in cases}
        self.assertEqual(by_error[
            "closure_body at 0x12 -> 0x456: closure_body at 0x9 -> 0xabc: "
            "lexical_recovery at 0x2: unresolved_outer_lexical: depth reaches outer environment"
        ], "closure_body: unresolved_outer_lexical")
        self.assertEqual(by_error[
            "closure_body at 0x77 -> 0x888: lexical_analysis at 0x1: "
            "unresolved_outer_lexical: different method"
        ], "closure_body: unresolved_outer_lexical")
        self.assertEqual(by_error[
            "class_body at 0x123 -> 0x456: class_body at 0x55 -> 0x777: "
            "unsupported_instruction: ldglobal at 0x13: not verified"
        ], "class_body: unsupported_instruction: ldglobal")

    def test_scan_and_compare_aggregate_rust_failure_keys(self):
        by_error = {case["error"]: case["key"] for case in golden_cases()}

        def key_for(error):
            self.assertIn(error, by_error)
            return by_error[error]

        closure_nested = (
            "closure_body at 0x1 -> 0x10: closure_body at 0x2 -> 0x20: "
            "budget_exceeded: depth"
        )
        cross_body = (
            "closure_body at 0x10: class_body at 0x20: "
            "unsupported_instruction: foo at 0x30: bar"
        )
        class_nested = (
            "class_body at 0x123 -> 0x456: class_body at 0x55 -> 0x777: "
            "unsupported_instruction: ldglobal at 0x13: not verified"
        )
        closure_budget = (
            "closure_body at 0x1: lexical_analysis at 0x2: unresolved_outer_lexical: inner"
        )
        lexical_root = "lexical_recovery at 0x9: unresolved_outer_lexical: different method"
        unsupported_root = "unsupported_instruction: ldglobal at 0x13: not verified"

        before_states = {
            "rec-1": closure_nested, "rec-2": cross_body, "rec-3": class_nested,
            "rec-4": unsupported_root, "rec-5": "JavaScript parse error", "rec-6": "",
        }
        after_states = {
            "rec-1": "", "rec-2": closure_budget, "rec-3": class_nested,
            "rec-4": "JavaScript parse error", "rec-5": "", "rec-6": lexical_root,
        }
        a, qa = self.fixture("agg-old", before_states)
        b, qb = self.fixture("agg-new", after_states)

        _, old_records = scan(a)
        _, new_records = scan(b)
        abc_sha = digest("abc")
        self.assertEqual(old_records, {
            (abc_sha, digest(rec)): key_for(err) if err else None
            for rec, err in before_states.items()
        })
        self.assertEqual(new_records, {
            (abc_sha, digest(rec)): key_for(err) if err else None
            for rec, err in after_states.items()
        })

        result = compare(a, b, qa, qb)
        reasons = result["by_first_failure"]
        previous = {rec: (key_for(err) if err else None) for rec, err in before_states.items()}
        current = {rec: (key_for(err) if err else None) for rec, err in after_states.items()}
        prev_emitted = {rec for rec, value in previous.items() if value is None}
        curr_emitted = {rec for rec, value in current.items() if value is None}
        prev_failures = [v for v in previous.values() if v is not None]
        curr_failures = [v for v in current.values() if v is not None]
        expected_reasons = {}
        for key in set(prev_failures) | set(curr_failures):
            previous_n = prev_failures.count(key)
            recovered_n = sum(previous[k] == key for k in curr_emitted - prev_emitted)
            same_n = sum(previous[r] == key and current[r] == key for r in previous)
            current_n = curr_failures.count(key)
            expected_reasons[key] = {
                "previous": previous_n, "recovered": recovered_n, "same_reason": same_n,
                "different_failure": previous_n - recovered_n - same_n,
                "newly_exposed": current_n - same_n, "current": current_n,
            }
        self.assertEqual(reasons, expected_reasons)
        # closure_body/class_body prefixes stay distinct and carry recovered counts.
        self.assertNotIn("budget_exceeded", reasons)
        self.assertEqual(reasons["closure_body: budget_exceeded"], {
            "previous": 1, "recovered": 1, "same_reason": 0,
            "different_failure": 0, "newly_exposed": 0, "current": 0,
        })
        self.assertIn("closure_body: unresolved_outer_lexical", reasons)
        self.assertIn("closure_body: class_body: unsupported_instruction: foo", reasons)
        self.assertEqual(reasons["class_body: unsupported_instruction: ldglobal"], {
            "previous": 1, "recovered": 0, "same_reason": 1,
            "different_failure": 0, "newly_exposed": 0, "current": 1,
        })
        self.assertEqual(reasons["unsupported_instruction: ldglobal"]["different_failure"], 1)
        self.assertEqual(reasons["JavaScript parse error"]["previous"], 1)
        self.assertEqual(reasons["JavaScript parse error"]["current"], 1)
        self.assertNotIn("0x", json.dumps(reasons))

    def test_category_does_not_leak_private_method_offsets_in_nested_wrappers(self):
        samples = [
            ("closure_body at 0xdeadbeef -> 0x7f00112233: "
             "closure_body at 0x99aa -> 0xbbcc: budget_exceeded: pc 0xdeadbeef",
             "closure_body: budget_exceeded"),
            ("class_body at 0xcafebabe: closure_body at 0xdead1234: "
             "unsupported_instruction: ldglobal at 0xdeadbeef: not verified",
             "class_body: closure_body: unsupported_instruction: ldglobal"),
            ("closure_body at 0x1111: class_body at 0x2222: closure_body at 0x3333: "
             "lexical_analysis at 0x4444: unresolved_outer_lexical: secret at 0xdead",
             "closure_body: class_body: closure_body: unresolved_outer_lexical"),
        ]
        for message, expected in samples:
            with self.subTest(message=message):
                for fn in (failure_key, category):
                    key = fn(message)
                    self.assertEqual(key, expected)
                    for token in ("0x", "dead", "cafe", "beef", "1111", "2222", "3333", "4444", "secret"):
                        self.assertNotIn(token, key)

    def test_optional_code_counts_cover_failed_entries_and_preserve_legacy_comparisons(self):
        states = {"ok": "", "unsupported": "a", "no-entry": "b", "metadata": "c"}
        a, qa = self.fixture("old", states)
        b, qb = self.fixture("new", states)
        summary = b / "summary.json"
        listing = b / "abc-0/modules.jsonl"
        rows = list(map(json.loads, listing.read_text(encoding="utf-8").splitlines()))
        for i, row in enumerate(rows):
            row.update(has_code=i < 3, has_entry_code=i < 2)
        text = "".join(json.dumps(row) + "\n" for row in rows)
        listing.write_text(text, encoding="utf-8")
        with self.assertRaises(ValueError):
            scan(b)
        report = json.loads(summary.read_text(encoding="utf-8"))
        counts = report["entries"][0]["counts"]
        counts.update(records_with_code=3, records_with_entry_code=2)
        summary.write_text(json.dumps(report), encoding="utf-8")
        self.assertEqual(compare(a, b, qa, qb)["retained"], 1)
        for index, change in [(0, dict(has_entry_code=False)), (1, dict(has_code=False)),
                              (2, dict(has_code=1)), (3, dict(has_code=True))]:
            modified = rows.copy()
            modified[index] = {**rows[index], **change}
            listing.write_text("".join(json.dumps(row) + "\n" for row in modified), encoding="utf-8")
            with self.assertRaises(ValueError):
                scan(b)
        listing.write_text(text, encoding="utf-8")
        counts.pop("records_with_code")
        summary.write_text(json.dumps(report), encoding="utf-8")
        with self.assertRaises(ValueError):
            scan(b)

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
