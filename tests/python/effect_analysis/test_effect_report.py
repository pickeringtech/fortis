"""R30: the effect report's rows and text (X-855), and the claims rule E-EFF-070 shares with it (D-964).

The case table tests/cases/effects/report.json is shared with compiler/crates/fortis-types/tests/effect_report.rs;
compiler/crates/fortisc/tests/effect_report.rs runs both commands on its sources and compares their records."""
import support
import unittest
from support import table_tests
from mopup.test_checker import LIB
from checker import check as checker
from checker import effect_report

KEYS = ("name", "line", "column", "exported", "implements", "inferred", "written", "could_be", "adds")


def check(test, data, expect):
    records = checker.check_source(LIB, data["source"], "report.ft")
    rejected = bool(effect_report.error_records(records))
    test.assertEqual(rejected, expect["rejected"], records)
    rows = [] if rejected else effect_report.rows(checker.LAST_TYPER, "report.ft")
    test.assertEqual([{k: r[k] for k in KEYS} for r in rows], expect["rows"])
    for r in rows:
        test.assertEqual((r["kind"], r["file"]), ("effects", "report.ft"))
        # could be: the written claims with the additions among them, in the grammar's order
        test.assertEqual([c for c in r["could_be"] if c not in r["written"]], r["adds"])
        test.assertTrue(set(r["adds"]) <= {"pure", "noalloc"})


class Report(unittest.TestCase):
    pass


table_tests(Report, "effects/report.json", check)


def row(name, inferred=(), written=(), adds=(), file="model.ft", line=1):
    could = list(written) + list(adds)
    order = effect_report.ORDER
    could = [c for c in could if c not in order] + [c for c in order if c in could]
    return {"kind": "effects", "file": file, "line": line, "column": 1, "name": name, "exported": False, "implements": False,
            "inferred": list(inferred), "written": list(written), "could_be": could, "adds": list(adds)}


class Text(unittest.TestCase):
    def test_the_preview_layout(self):
        rows = [row("parseLine", ["fail"], ["try"], ["pure"]), row("total", [], [], ["pure", "noalloc"]),
                row("save", ["io", "fail"], ["try"])]
        self.assertEqual(effect_report.text(rows),
                         "parseLine   inferred {fail}       written try   could be: pure try\n"
                         "total       inferred {}           written -     could be: pure noalloc\n"
                         "save        inferred {io, fail}   written try   (as written)\n")

    def test_several_files_are_named(self):
        text = effect_report.text([row("f", file="a.ft"), row("g", file="b.ft")])
        self.assertEqual(text, "a.ft\nf   inferred {}   written -   (as written)\n\nb.ft\ng   inferred {}   written -   (as written)\n")

    def test_no_rows_no_text(self):
        self.assertEqual(effect_report.text([]), "")

    def test_a_contract_comes_before_the_modifiers(self):
        self.assertEqual(effect_report.ordered(["Fast"], {"noalloc", "pure", "try"}), ["Fast", "pure", "noalloc", "try"])


class Supported(unittest.TestCase):
    """The rule itself, on a summary: what a body proves, never a claim its summary leaves possible."""

    def summary(self, *effects, terms=None):
        from checker.effects import Summary
        s = Summary()
        for e in effects:
            s.add(e)
        if terms:
            s.term("T", "cleanup")
        return s

    def sig(self, body=True):
        from checker.decls import Sig
        from checker.types import INT
        return Sig("f", [], INT, None, (), (), False, None, object() if body else None)

    class Ty:
        @staticmethod
        def authority_params(sig):
            return set()

    def test_cases(self):
        ty = self.Ty()
        self.assertEqual(effect_report.supported(ty, self.sig(), self.summary()), ["pure", "noalloc"])
        self.assertEqual(effect_report.supported(ty, self.sig(), self.summary("alloc", "fail")), ["pure"])
        self.assertEqual(effect_report.supported(ty, self.sig(), self.summary("io")), ["noalloc"])
        self.assertEqual(effect_report.supported(ty, self.sig(), self.summary(), is_observed=True), ["pure"])
        self.assertEqual(effect_report.supported(ty, self.sig(), self.summary(terms=True)), [])
        self.assertEqual(effect_report.supported(ty, self.sig(body=False), self.summary()), [])
        self.assertEqual(effect_report.supported(ty, self.sig(), None), [])

    def test_a_possible_effect_is_not_proof(self):
        s = self.summary()
        s.add_uncertain("mutate", "proved", "possible")
        self.assertEqual(effect_report.supported(self.Ty(), self.sig(), s), ["noalloc"])


if __name__ == "__main__":
    unittest.main()
