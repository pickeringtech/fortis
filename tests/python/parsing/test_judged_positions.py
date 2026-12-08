"""LR 3.2; D-1096: a source is judged as a module, then as a function body wrapped in `{ `; the interpretation that got
further is reported, in the source's own columns, so the wrapper's two columns never move a first-line record. A body
reading that stops on a declaration head reports the module reading (D-57.8); a call-site `try` has its own message
(D-57.10); both checkers give one `found_token` (D-57.7)."""
import os
import unittest

from support import table_tests, ROOT
import parser
import run


REC = parser.load_grammar(os.path.join(str(ROOT), "reference", "grammar", "fortis.ebnf"))


def check(test, source, expect):
    run.RECORDS.clear()
    run.CURRENT_FILE[0] = "example.ft"
    ok, _why, code, line, col, form = run.judge(REC, source)
    test.assertFalse(ok)
    test.assertEqual((code, line, col), (expect["code"], expect["line"], expect["column"]))
    test.assertEqual([(r["code"], r["line"], r["column"]) for r in run.RECORDS][:1], [(expect["code"], expect["line"], expect["column"])])
    if "found_token" in expect:
        test.assertEqual(run.RECORDS[0]["fields"]["found_token"], expect["found_token"])
    if "message" in expect:
        test.assertEqual(run.RECORDS[0]["message"], expect["message"])
    if "form" in expect:
        test.assertEqual(form, expect["form"])


class JudgedPositions(unittest.TestCase):
    pass


table_tests(JudgedPositions, "parser/judged_positions.json", check)
