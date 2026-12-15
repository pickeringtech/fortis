"""E-INT-004 at check time (LR 4.1, 12.5; X-1451; D-3045, D-3046): the reference checker names the pool launches whose
work native code runs on the scheduler's thread, with the native build's reason, from the shared case table
tests/cases/pools/pool_placement.json, which fortis-types' tests/pool_placement.rs reads too."""
import json
import unittest

from support import ROOT
import names
import parser
from checker import check, pool_placement
from checker.types import FnT, Named, OptionalT, TupleT, TypeParam

CASES = json.loads((ROOT / "tests" / "cases" / "pools" / "pool_placement.json").read_text(encoding="utf-8"))
_LIB = []


def library():
    if not _LIB:
        _LIB.append(names.Library(parser.load_grammar(str(ROOT / "reference" / "grammar" / "fortis.ebnf"))))
    return _LIB[0]


class Cases(unittest.TestCase):
    def test_each_case_names_its_launches_with_the_build_s_reason(self):
        for case in CASES:
            with self.subTest(case["name"]):
                records = check.check_source(library(), case["input"]["source"], "pools.ft")
                self.assertEqual([r for r in records if r.get("severity") != "warning"], [])
                got = [[r["line"], r["fields"]["pool"], r["fields"]["reproduction"].split(": ", 1)[1]] for r in records if r["code"] == "E-INT-004"]
                self.assertEqual(got, case["expect"]["warnings"])
                for r in records:
                    if r["code"] == "E-INT-004":
                        self.assertEqual((r["severity"], r["rule"]), ("warning", "LANG-12-05"))


class Bound(unittest.TestCase):
    def test_what_native_code_keeps_on_the_program_s_thread(self):
        class Typer:
            def decl_of(self, t):
                return None
        ty = Typer()
        for free in (Named("Int"), Named("List", (Named("String"),)), Named("Shared", (Named("Mutex", (Named("Int"),)),)),
                     OptionalT(Named("Console")), TupleT((Named("Bytes"), Named("Failure"))), Named("Mailer"), Named("Outbox")):
            self.assertFalse(pool_placement.bound(ty, free), free)
        # a `Shared`, `Weak` or `Mutex` handle crosses natively, but pooled work holding one stays on the scheduler's
        # thread with its own reason (review findings of 11 December; D-3048)
        for handle in (Named("Shared", (Named("Int"),)), Named("List", (Named("Weak", (Named("Int"),)),)), Named("Mutex", (Named("Int"),))):
            self.assertEqual(pool_placement.crossing(ty, handle), pool_placement.HANDLE, handle)
        self.assertEqual(pool_placement.crossing(ty, Named("Shared", (Named("Random"),))), pool_placement.BOUND)
        self.assertIsNone(pool_placement.crossing(ty, Named("Outbox")))
        for held in (FnT((), Named("Int")), TypeParam("T"), Named("Random"), Named("Tx"), Named("List", (FnT((), Named("Int")),)),
                     Named("Shared", (Named("Random"),))):
            self.assertTrue(pool_placement.bound(ty, held), held)

    def test_a_scope_comes_before_the_earliest_await_of_its_body(self):
        fact = {"events": [((9, 3), "late"), ((4, 2), "early")], "scope": False, "awaits": []}
        self.assertEqual(pool_placement.reason_of(fact, "function f"), "early")
        fact["scope"] = True
        self.assertEqual(pool_placement.reason_of(fact, "method T.f"), "`f` opens a `scope`, whose tasks run on the scheduler's executor")


if __name__ == "__main__":
    unittest.main()
