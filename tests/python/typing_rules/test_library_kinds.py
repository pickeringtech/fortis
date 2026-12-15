"""The standard library's failure kinds in the checker (LR 10.3, 4.3; D-58.10, X-1401), each row shared with
fortis-types/tests/library_kinds.rs: a prelude kind is a prelude name and a host kind an import of fortis.host; a kind
binds only the payload fields every operation raising it gives; a program may construct one, name one in `expect ...
fails` and in a `failures:` key, and shadow one with its own declaration; and the candidates of an undeclared `is X`
are the module's errors as before, with a standard kind only when it is within two edits of X."""
import unittest
from support import table_tests
from effect_analysis.test_core import LIB
from checker import check as checker


def kinds_check(test, data, expect):
    """The record codes; where the row names them, each record as `CODE@LINE:COLUMN`, a message fragment, and the
    candidates of the first E-NAM-001."""
    records = checker.check_source(LIB, data["source"], "kinds.ft")
    test.assertEqual(sorted({r["code"] for r in records}), sorted(expect["codes"]), records)
    if "records" in expect:
        test.assertEqual([f"{r['code']}@{r['line']}:{r['column']}" for r in records], expect["records"], records)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in records), records)
    if "candidates" in expect:
        first = next(r for r in records if r["code"] == "E-NAM-001")
        test.assertEqual(first["fields"]["candidates"], expect["candidates"], records)


class LibraryKinds(unittest.TestCase):
    pass


table_tests(LibraryKinds, "types/library_kinds.json", kinds_check)


if __name__ == "__main__":
    unittest.main()
