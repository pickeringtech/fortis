"""D-871: the checker report stays well under the 2 MB a tracked file may have (hygiene_check.py)."""
import json
import os
import tempfile
import unittest

from support import ROOT  # noqa: F401  (puts conformance/tools on the path)
import checker_check
import hygiene_check

FULL = {"class": "Effect", "code": "E-EFF-001", "column": 11, "fields": {"required_contract": "pure", "violating_effect": "io"},
        "file": "conformance/programs/example.ft", "line": 14, "message": "function wrap is declared `pure` but its body has the `io` effect",
        "rule": "LANG-11-01", "severity": "error", "status": "violated"}


def result(fid, status, diagnostics):
    return {"id": fid, "path": f"conformance/programs/{fid}.ft", "verdict": "reject", "codes": ["E-EFF-001"], "stage": "core",
            "packages": [], "status": status, "backend": "checker", "commit": "692b18b0", "sha256": "0" * 64,
            "command": "python3 -I conformance/tools/checker_check.py", "expected": "reject:E-EFF-001 at 14:E-EFF-001",
            "observed": "reject:E-EFF-001 at 14:E-EFF-001", "diagnostics": diagnostics}


def written(results):
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "checker", "results.json")
        checker_check.write_report(results, out)
        with open(out, encoding="utf-8") as f:
            return f.read()


class CheckerReport(unittest.TestCase):
    def test_one_compact_result_per_line(self):
        results = [result("a", "PASS", [FULL]), result("b", "FAIL", [FULL]), result("c", "INFO", [])]
        text = written(results)
        lines = text.split("\n")
        self.assertEqual(lines[0], '{"results": [')
        self.assertEqual(lines[-2:], ["]}", ""])
        self.assertEqual(len(lines), len(results) + 3)
        for line, r in zip(lines[1:-2], results):
            self.assertEqual(json.loads(line.rstrip(",")), checker_check.stored(r))
            self.assertTrue(line.startswith('{"id":'), line)

    def test_report_parses_with_every_result_and_field(self):
        results = [result(str(i), "PASS", []) for i in range(5)]
        self.assertEqual(json.loads(written(results)), {"results": results})
        self.assertEqual(json.loads(written([])), {"results": []})

    def test_passing_result_keeps_where_each_finding_is(self):
        kept = checker_check.stored(result("a", "PASS", [FULL]))["diagnostics"]
        self.assertEqual(kept, [{"code": "E-EFF-001", "severity": "error", "line": 14, "column": 11}])

    def test_failing_result_keeps_full_records(self):
        r = result("b", "FAIL", [FULL])
        self.assertEqual(checker_check.stored(r), r)

    def test_stored_does_not_change_the_result_it_is_given(self):
        r = result("a", "INFO", [FULL])
        checker_check.stored(r)
        self.assertEqual(r["diagnostics"], [FULL])

    def test_twice_todays_corpus_fits_under_the_hygiene_limit(self):
        # 2,191 judged fixtures on master 692b18b0, about a fifth of them rejects with two findings each
        n = 2 * 2191
        results = [result(f"fixture-{i:05d}", "PASS", [FULL, FULL] if i % 5 == 0 else []) for i in range(n)]
        self.assertLess(len(written(results).encode("utf-8")), hygiene_check.LIMIT)


if __name__ == "__main__":
    unittest.main()
