"""D-2369: a list's element at a literal index is a place (LR 7.2), so an owned position asks the marker of it that it
asks of a field path (LR 7.5); its correction parses and, applied, leaves the program with no record. The rows are
shared with fortis-types (tests/element_markers.rs)."""
import unittest

from support import ROOT, table_tests
import names
import parser
from checker.check import check_source

LIB = names.Library(parser.load_grammar(str(ROOT / "reference" / "grammar" / "fortis.ebnf")))


def apply(source, edit):
    """The source with one correction edit applied (lines and columns from 1, the end column exclusive)."""
    lines = source.split("\n")
    line = lines[edit["line"] - 1]
    lines[edit["line"] - 1] = line[:edit["column"] - 1] + edit["replacement"] + line[edit["end_column"] - 1:]
    return "\n".join(lines)


def element(test, data, expect):
    records = check_source(LIB, data["source"], "elements.ft")
    test.assertEqual(sorted(set(r["code"] for r in records)), sorted(expect["codes"]), records)
    if "message" in expect:
        test.assertTrue(any(expect["message"] in r["message"] for r in records), records)
    if "replacement" not in expect:
        return
    own = [r for r in records if r["code"] == "E-OWN-001"]
    if expect["replacement"] is None:
        test.assertFalse(any(r.get("correction") for r in own), own)
        return
    edits = own[0]["correction"]["edits"]
    test.assertEqual([e["replacement"] for e in edits], [expect["replacement"]])
    test.assertEqual(check_source(LIB, apply(data["source"], edits[0]), "elements.ft"), [])


class ElementMarkers(unittest.TestCase):
    pass


table_tests(ElementMarkers, "ownership/element_markers.json", element)

if __name__ == "__main__":
    unittest.main()
