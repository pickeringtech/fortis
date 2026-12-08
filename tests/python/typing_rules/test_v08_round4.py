"""v0.8 review round 4's checker rules (stream P5-checkers), the table shared with
fortis-types/tests/v08_round4.rs: a probe activation shares the module's tree and name counts, so a correction made
while typing a lambda, an enum operand or a generic body's storage does not crash (D-2050); a member written on a
temporary whose type arguments nothing fixed is E-TYP-160 at the member (LR 6.10; D-2051); a use in an
interpolation hole is a use, for the corrections that must not break one (D-2052); and `Failure(…)` records keep
their own spans, the module declaring each error name once (LR 10.3; D-2053)."""
import unittest
from support import table_tests
from effect_analysis.test_core import LIB
from checker import check as checker
from typing_rules.test_v08_round2 import apply_edits


def round4_check(test, data, expect):
    """The record codes; every record as `code@line:column`, in order; where the row names them, every correction's
    replacement in record order and a message fragment; and with `applied`, the program with every correction
    applied checks with no record."""
    records = checker.check_source(LIB, data["source"], "rules.ft")
    test.assertEqual(sorted({r["code"] for r in records}), sorted(expect["codes"]), records)
    if "records" in expect:
        test.assertEqual([f"{r['code']}@{r['line']}:{r['column']}" for r in records], expect["records"], records)
    edits = [e for r in records if r.get("correction") for e in r["correction"]["edits"]]
    if "replacements" in expect:
        test.assertEqual([e["replacement"] for e in edits], expect["replacements"], records)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in records), records)
    if expect.get("applied"):
        fixed = apply_edits(data["source"], edits)
        test.assertEqual(checker.check_source(LIB, fixed, "rules.ft"), [], fixed)


class Round4(unittest.TestCase):
    pass


table_tests(Round4, "types/v08_round4.json", round4_check)


class HoleTokens(unittest.TestCase):
    def test_hole_tokens_follow_their_string(self):
        """`with_hole_tokens` puts each hole's tokens after its string token, at their places in the file, a hole's
        own holes included (D-2052)."""
        import lexer
        from checker.typer import with_hole_tokens
        toks = lexer.lex('let s = "a ${f(x)} ${"${y}"}"\n')
        lower = [(t.text, t.line, t.col) for t in with_hole_tokens(toks) if t.kind == "LOWER"]
        self.assertEqual(lower, [("s", 1, 5), ("f", 1, 14), ("x", 1, 16), ("y", 1, 25)])


class DistinctRecords(unittest.TestCase):
    def test_distinct_record_keeps_its_column(self):
        """A record whose correction edits its own span is kept apart from one at another column of its line, and
        `rec` returns the record that stands for each (D-2053)."""
        from checker.decls import DeclChecker
        from lexer import Token
        dc = DeclChecker.__new__(DeclChecker)
        dc.records, dc.file = [], "rules.ft"
        fields = {"expected_type": "e", "actual_type": "a", "primary_span": "s"}
        first = dc.rec("E-TYP-040", "m", "LANG-06-01", Token("UPPER", "Failure", 1, 3), fields, distinct=True)
        second = dc.rec("E-TYP-040", "m", "LANG-06-01", Token("UPPER", "Failure", 1, 9), fields, distinct=True)
        again = dc.rec("E-TYP-040", "m", "LANG-06-01", Token("UPPER", "Failure", 1, 9), fields, distinct=True)
        merged = dc.rec("E-TYP-040", "m", "LANG-06-01", Token("UPPER", "Failure", 1, 12), fields)
        self.assertEqual([r["column"] for r in dc.records], [3, 9])
        self.assertIs(again, second)
        self.assertIs(merged, first)
