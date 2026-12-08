"""The syntax step's report, conformance/results.json, is one compact result per line (D-1633, X-1180)."""
import support

import json
import unittest

import run


class SyntaxReport(unittest.TestCase):
    def row(self, n):
        return {"id": f"LR-2-{n:02}", "path": f"conformance/corpus/LR-2-{n:02}.ft", "status": "PASS",
                "note": "naïve — a note", "codes": ["E-SYN-001"], "diagnostics": [{"code": "E-SYN-001"}]}

    def test_the_report_reads_back_as_the_indented_form_did(self):
        results = [self.row(n) for n in range(1, 4)]
        text = run.write_report("reference/grammar/fortis.ebnf", results)
        self.assertEqual(json.loads(text), {"grammar": "reference/grammar/fortis.ebnf", "results": results})
        self.assertTrue(text.endswith("]}\n"))

    def test_each_result_is_one_line_so_one_fixture_is_one_changed_line(self):
        results = [self.row(n) for n in range(1, 6)]
        lines = run.write_report("g", results).splitlines()
        self.assertEqual(len(lines), len(results) + 2)
        for line, result in zip(lines[1:-1], results):
            self.assertEqual(json.loads(line.rstrip(",")), result)
        self.assertTrue(all(line.isascii() for line in lines))

    def test_no_results_is_an_empty_list(self):
        self.assertEqual(json.loads(run.write_report("g", [])), {"grammar": "g", "results": []})

    def test_the_compact_form_is_a_quarter_smaller_than_the_indented_one(self):
        results = [self.row(n) for n in range(200)]
        compact = len(run.write_report("g", results).encode())
        indented = len((json.dumps({"grammar": "g", "results": results}, indent=2) + "\n").encode())
        self.assertLess(compact, indented * 0.75)


if __name__ == "__main__":
    unittest.main()
