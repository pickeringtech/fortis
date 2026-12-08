"""v0.8 review rounds 2 and 3's checker rules (streams K9 and K10), each table shared with
fortis-types/tests/v08_round2.rs:
`Array.set`'s index proof (LR 6.7; D-1891), the length facts an element write keeps (LR 6.3; D-1892), `Instant`
outside `Comparable` (LR 6.10; D-1896), and corrections that fix the program they are offered for (D-1893, D-1894,
D-1895): each row's corrections, applied, give a program both checkers accept. Round 3 (K10): a correction is
withheld where applying it adds a record (D-2012), an edit is spliced from the source (D-2013), `Failure(…)` has no
constructor (D-2015), and in types/v08_round3.json an optional outcome built from its expected type (D-2011), an
index below several collections (D-2014) and a failure's case named as written (D-2016)."""
import unittest
from support import table_tests
from effect_analysis.test_core import LIB
from checker import check as checker


def apply_edits(source, edits):
    """The source with every edit applied, the last first, as an agent applies a record's correction."""
    lines = source.split("\n")
    for e in sorted(edits, key=lambda e: (e["line"], e["column"]), reverse=True):
        line = lines[e["line"] - 1]
        lines[e["line"] - 1] = line[:e["column"] - 1] + e["replacement"] + line[e["end_column"] - 1:]
    return "\n".join(lines)


def rules_check(test, data, expect):
    """The record codes; where the row names them, every correction's replacement in record order and a message
    fragment; and with `applied`, the program with every correction applied checks with no record."""
    records = checker.check_source(LIB, data["source"], "rules.ft")
    test.assertEqual(sorted({r["code"] for r in records}), sorted(expect["codes"]), records)
    edits = [e for r in records if r.get("correction") for e in r["correction"]["edits"]]
    if "replacements" in expect:
        test.assertEqual([e["replacement"] for e in edits], expect["replacements"], records)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in records), records)
    if expect.get("applied"):
        fixed = apply_edits(data["source"], edits)
        test.assertEqual(checker.check_source(LIB, fixed, "rules.ft"), [], fixed)


class ArraySetIndex(unittest.TestCase):
    pass


table_tests(ArraySetIndex, "types/array_set_index.json", rules_check)


class IndexFacts(unittest.TestCase):
    pass


table_tests(IndexFacts, "types/index_facts.json", rules_check)


class InstantOrder(unittest.TestCase):
    pass


table_tests(InstantOrder, "types/instant_order.json", rules_check)


class AppliedCorrections(unittest.TestCase):
    pass


table_tests(AppliedCorrections, "diagnostics/applied_corrections.json", rules_check)


class Round3(unittest.TestCase):
    pass


table_tests(Round3, "types/v08_round3.json", rules_check)
