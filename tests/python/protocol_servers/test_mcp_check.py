"""mcp_check.py's own helpers (v0.9 R10, R13): its independent reading of the code table, and its result checks."""
import json
import unittest

import support  # noqa: F401  (makes conformance/tools importable)
import mcp_check


class CodeTable(unittest.TestCase):
    TABLE = ("# Codes\n\n## Ownership (E-OWN)\n\n| Code | Rule | LR | Trigger | Correction | Pairs |\n|---|---|---|---|---|---|\n"
             "| E-OWN-001 | LANG-07-01 | LR 7.5 | a place without a marker | `copy a` \\| `move a` | [07](07.md) |\n"
             "| E-OWN-001 | LANG-07-02 | LR 7.6 | again | x | y |\n\nprose | not a row\n")

    def test_rows_by_code_under_their_heading(self):
        rows = mcp_check.code_rows(self.TABLE)
        self.assertEqual(list(rows), ["E-OWN-001"])
        self.assertEqual(len(rows["E-OWN-001"]), 2)
        first = rows["E-OWN-001"][0]
        self.assertEqual(first["class"], "Ownership (E-OWN)")
        self.assertEqual(first["correction"], "`copy a` | `move a`")
        self.assertEqual(first["lr"], "LR 7.5")

    def test_the_repository_table_has_every_class_heading(self):
        rows = mcp_check.code_rows((support.ROOT / "docs" / "agent" / "codes.md").read_text(encoding="utf-8"))
        self.assertIn("E-NAM-002", rows)
        self.assertTrue(all(r["class"] for rs in rows.values() for r in rs))


class Results(unittest.TestCase):
    def result(self, content, text=None):
        return {"result": {"content": [{"type": "text", "text": text if text is not None else json.dumps(content)}], "structuredContent": content, "isError": False}}

    def test_a_result_carries_its_snapshot_and_its_text(self):
        content = {"snapshot": "a" * 64, "records": []}
        self.assertEqual(mcp_check.structured(self.result(content)), (False, content))
        for bad in ({"snapshot": "short", "records": []}, {"records": []}):
            with self.assertRaises(mcp_check.Failure):
                mcp_check.structured(self.result(bad))
        with self.assertRaises(mcp_check.Failure):
            mcp_check.structured(self.result(content, text="{}"))
        with self.assertRaises(mcp_check.Failure):
            mcp_check.structured({"error": {"code": -32602}})

    def test_compare_keeps_the_batch_order(self):
        failures = []
        a, b = {"code": "E-A", "line": 1}, {"code": "E-B", "line": 2}
        self.assertTrue(mcp_check.compare(failures, "same", [a, b], [a, b]))
        self.assertFalse(mcp_check.compare(failures, "order", [a, b], [b, a]))
        self.assertFalse(mcp_check.compare(failures, "count", [a, a], [a]))
        self.assertEqual([f["what"] for f in failures], ["order", "count"])
        self.assertIn("order", failures[0])
        self.assertEqual(failures[1]["server_only"], [mcp_check.canonical(a)])


if __name__ == "__main__":
    unittest.main()
