"""v1.0 stream KT's type rules, each table shared with fortis-types/tests/kt_type_rules.rs: a type is written with
exactly the type arguments its declaration takes, at every depth (LR 6.10; D-2062, D-2080, X-1319); a function type's
result refinement is judged through every type argument (LR 8.4; D-2081, X-1320); a specialisation's forwarded
argument is an argument of the base's parameter (LR 11.8; D-2082, X-1320); and each branch of an if-expression without
`give` keeps its own unused-value record (LR 5.5; D-2083)."""
import unittest
from support import table_tests
from effect_analysis.test_core import LIB
from checker import check as checker


def kt_check(test, data, expect):
    """The record codes; where the row names them, each record as `CODE@LINE:COLUMN` in record order, every
    correction's replacement in record order, and a message fragment."""
    records = checker.check_source(LIB, data["source"], "rules.ft")
    test.assertEqual(sorted({r["code"] for r in records}), sorted(expect["codes"]), records)
    if "records" in expect:
        test.assertEqual([f"{r['code']}@{r['line']}:{r['column']}" for r in records], expect["records"], records)
    if "replacements" in expect:
        got = [e["replacement"] for r in records if r.get("correction") for e in r["correction"]["edits"]]
        test.assertEqual(got, expect["replacements"], records)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in records), records)


class TypeRules(unittest.TestCase):
    pass


table_tests(TypeRules, "types/kt_type_rules.json", kt_check)


if __name__ == "__main__":
    unittest.main()
