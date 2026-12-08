"""LR 3.6, 8.1 (D-1758): a record inside a string's interpolation hole is in the source's columns, and so are its
correction's edits: applied, E-SYN-014's correction gives a module that parses. The table is shared with
fortis-syntax's tests/hole_positions.rs and fortis-fmt's tests/modifier_order.rs (`fmt` applies the same edit)."""
import os
import unittest

from support import table_tests, ROOT
import parser
import run


REC = parser.load_grammar(os.path.join(str(ROOT), "reference", "grammar", "fortis.ebnf"))


def check(test, source, expect):
    run.RECORDS.clear()
    run.CURRENT_FILE[0] = "example.ft"
    ok, _why, code, line, col = run.try_parse(REC, source, "module")
    if expect["code"] is None:
        test.assertTrue(ok)
        return
    test.assertEqual((code, line, col), (expect["code"], expect["line"], expect["column"]))
    record = run.RECORDS[0]
    test.assertEqual((record["code"], record["line"], record["column"]), (expect["code"], expect["line"], expect["column"]))
    edits = (record.get("correction") or {}).get("edits")
    if expect["edit"] is None:
        test.assertIsNone(edits)
        return
    [edit] = edits
    test.assertEqual([edit["column"], edit["end_column"], edit["replacement"]], expect["edit"])
    lines = source.split("\n")
    row = lines[edit["line"] - 1]
    lines[edit["line"] - 1] = row[:edit["column"] - 1] + edit["replacement"] + row[edit["end_column"] - 1:]
    fixed = "\n".join(lines)
    test.assertEqual(fixed, expect["fixed"])
    run.RECORDS.clear()
    test.assertTrue(run.try_parse(REC, fixed, "module")[0], fixed)


class HolePositions(unittest.TestCase):
    pass


table_tests(HolePositions, "parser/hole_positions.json", check)
