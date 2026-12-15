"""v0.9 K-a: static rule identities and correction boundaries, shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker.check import check_source
import names
import lexer
import diagnostics


def check(test, data, expect):
    lib = LIB
    if data.get("modules"):
        lib = names.Library(LIB.rec)
        for name, source in data["modules"].items():
            parsed = lib.rec.parse(lexer.lex(source), "module")
            lib.modules[name] = names.LibraryModule(name + ".ft", lib.rec, parsed, "sample")
    records = check_source(lib, data["source"], "static.ft", module="main", package="sample" if data.get("modules") else "")
    matches = [r for r in records if r["code"] == expect["code"]]
    test.assertTrue(matches, records)
    if "count" in expect:
        test.assertEqual(len(matches), expect["count"], matches)
    record = matches[0]
    test.assertEqual(diagnostics.validate(record), [])
    test.assertEqual(record["rule"], expect["rule"], record)
    if "message" in expect:
        test.assertIn(expect["message"], record["message"])
    for key, value in expect.get("fields", {}).items():
        test.assertEqual(record["fields"].get(key), value)
    if expect.get("no_correction"):
        test.assertNotIn("correction", record)
    if "edits" in expect:
        # the correction's edits, each where it applies and what it writes (the file left out)
        got = [{k: v for k, v in e.items() if k != "file"} for e in record["correction"]["edits"]]
        test.assertEqual(got, expect["edits"])


class StaticRecords(unittest.TestCase):
    pass


table_tests(StaticRecords, "diagnostics/static_records.json", check)
