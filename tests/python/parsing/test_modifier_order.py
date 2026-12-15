"""LR 8.1 (D-59.4): single-word modifiers parse in any order; another order than the canonical one, or a word written
twice, is E-SYN-014 at the first word out of place, with a correction that writes them in canonical order."""
import os
import unittest

from support import table_tests, ROOT
import lexer
import parser
import run


REC = parser.load_grammar(os.path.join(str(ROOT), "reference", "grammar", "fortis.ebnf"))


def check(test, source, expect):
    run.RECORDS.clear()
    run.CURRENT_FILE[0] = "example.ft"
    ok, _why, code, line, col, _form = run.judge(REC, source)
    test.assertFalse(ok)
    test.assertEqual((code, line, col), (expect["code"], expect["line"], expect["column"]))
    [r] = run.RECORDS
    test.assertEqual((r["rule"], r["fields"]["found_token"], r["fields"]["expected_tokens"]), ("LANG-08-01", expect["found"], [expect["canonical"]]))
    test.assertEqual(r["message"], expect["message"])
    [e] = r["correction"]["edits"]
    test.assertEqual([e["line"], e["column"], e["end_line"], e["end_column"]], expect["edit"])
    test.assertEqual(e["replacement"], expect["canonical"])
    # the correction applied gives a source the judge accepts
    lines = source.split("\n")
    row = lines[e["line"] - 1]
    lines[e["line"] - 1] = row[:e["column"] - 1] + e["replacement"] + row[e["end_column"] - 1:]
    run.RECORDS.clear()
    test.assertTrue(run.judge(REC, "\n".join(lines))[0], run.RECORDS)


class ModifierOrder(unittest.TestCase):
    def test_the_canonical_order_is_accepted(self):
        run.RECORDS.clear()
        ok = run.judge(REC, "export trusted pure noalloc async try recovers func f() Int\n")[0]
        self.assertTrue(ok, run.RECORDS)

    def test_the_order_is_the_formatter_s(self):
        # `coercion` is last, directly before `func` (LR 8.5, X-1413)
        self.assertEqual(list(parser.MODIFIER_ORDER), ["trusted", "pure", "noalloc", "async", "try", "recovers", "coercion"])


table_tests(ModifierOrder, "parser/modifier_order.json", check)
