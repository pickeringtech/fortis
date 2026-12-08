"""DEL-44 DW-10 and PROG-NFR-16: the safety review generator (X-1237)."""
import importlib.util
import unittest
from unittest.mock import patch

import support

path = support.ROOT / "docs/delivery/tools/safety_review.py"
if not path.exists():
    raise unittest.SkipTest("the maintainers' safety review generator is absent from the public tree")
spec = importlib.util.spec_from_file_location("safety_review_under_test", path)
sr = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sr)


class Generated(unittest.TestCase):
    """On a register of its own, so another stream's new or fixed record never fails these tests; the live review is
    checked at the cut by `safety_review.py --check` (the release record's invocations)."""
    REGISTER = [
        {"id": "D-900001", "status": "fixed", "severity": "high", "fix": "conformance/programs/log_fields_no_authority.ft"},
        {"id": "D-900002", "status": "open", "severity": "low", "kind": "loud-refusal", "workaround": "Run it on the VM."},
        {"id": "D-900003", "status": "open", "severity": "high", "kind": "soundness"},
        {"id": "D-900004", "status": "open", "severity": "low", "kind": "performance"},
        {"id": "D-900005", "status": "fixed", "severity": "low", "kind": "loud-refusal"},
    ]
    DECISIONS = {"D-900002": ("accepted", "a loud refusal"), "D-900003": ("release-blocking", "soundness"), "D-900005": ("accepted", "x")}

    def build(self, register=None, decisions=None):
        with patch.dict(sr.DECISIONS, decisions if decisions is not None else self.DECISIONS, clear=True):
            return sr.build(register if register is not None else self.REGISTER)

    def test_decisions(self):
        doc, problems, notes = self.build()
        self.assertEqual(problems, [])
        by = {r["defect"]: r for r in doc["reviews"]}
        self.assertEqual(sorted(by), ["D-900001", "D-900002", "D-900003"])
        self.assertEqual((by["D-900002"]["decision"], by["D-900002"]["release_blocking"], by["D-900002"]["workaround"]), ("accepted", False, "Run it on the VM."))
        self.assertEqual((by["D-900003"]["decision"], by["D-900003"]["release_blocking"]), ("release-blocking", True))
        self.assertEqual(by["D-900001"]["kept_fixed_by"], ["conformance/programs/log_fields_no_authority.ft"])
        self.assertEqual(len(notes), 1)
        self.assertIn("D-900005", notes[0])

    def test_open_record_without_a_decision(self):
        _, problems, _ = self.build(decisions={"D-900002": self.DECISIONS["D-900002"]})
        self.assertEqual(len(problems), 1)
        self.assertIn("D-900003", problems[0])

    def test_accepted_needs_a_workaround(self):
        register = [dict(self.REGISTER[1], workaround="")] + self.REGISTER[2:3]
        _, problems, _ = self.build(register)
        self.assertTrue(any("D-900002 is accepted but its record has no workaround" in p for p in problems))

    def test_an_open_security_record_is_judged(self):
        # X-1331: an open security record, of any severity, is in scope and needs a decision (D-1793, D-1785 were not)
        register = self.REGISTER + [{"id": "D-900009", "status": "open", "severity": "medium", "kind": "security", "workaround": "a private root"},
                                    {"id": "D-900010", "status": "open", "severity": "low", "kind": "security"},
                                    {"id": "D-900011", "status": "fixed", "severity": "low", "kind": "security"}]
        doc, problems, _ = self.build(register)
        self.assertEqual(sorted(p.split(" ")[0] for p in problems), ["D-900009", "D-900010"])
        residual = "The recorded residual race of the strongest std-only form; the owner's decision of 16 November 2026 on D-1305 carries it."
        decisions = dict(self.DECISIONS, **{"D-900009": ("accepted", residual), "D-900010": ("release-blocking", "a hole")})
        doc, problems, _ = self.build(register, decisions)
        by = {r["defect"]: r for r in doc["reviews"]}
        self.assertEqual(problems, [])
        self.assertEqual((by["D-900009"]["decision"], by["D-900009"]["workaround"]), ("accepted", "a private root"))
        self.assertTrue(by["D-900010"]["release_blocking"])
        self.assertNotIn("D-900011", by)                 # a fixed low record is out of scope

    def test_an_accepted_security_record_is_the_d1305_residual(self):
        # grok 6 (v1.0 round 2): any other reason for accepting an open security record blocks (X-343, X-1340)
        register = self.REGISTER + [{"id": "D-900009", "status": "open", "severity": "high", "kind": "security", "workaround": "a private root"}]
        for reason in ("Inconvenient; not a residual race of the strongest std-only form.", "a residual", "",
                       "The recorded residual race of the strongest std-only form.", "The owner's decision of 16 November 2026 on D-1305 carries it.",
                       "The recorded residual race; the owner's decision of 16 November 2026 on D-1306 carries it."):
            _, problems, _ = self.build(register, dict(self.DECISIONS, **{"D-900009": ("accepted", reason)}))
            self.assertTrue(any(p.startswith("D-900009 is an open security record accepted without") for p in problems), reason)
        for reason in ("The recorded residual race of the strongest std-only form; the owner's decision of 16 November 2026 on D-1305 carries it.",
                       sr.DECISIONS["D-1784"][1], sr.DECISIONS["D-1793"][1], sr.DECISIONS["D-2107"][1]):
            _, problems, _ = self.build(register, dict(self.DECISIONS, **{"D-900009": ("accepted", reason)}))
            self.assertEqual(problems, [], reason)
        # a loud refusal or a limitation is accepted on its own reason
        _, problems, _ = self.build(self.REGISTER, dict(self.DECISIONS, **{"D-900002": ("accepted", "Inconvenient.")}))
        self.assertEqual(problems, [])

    def test_the_live_security_records_are_decided(self):
        for i in ("D-1784", "D-1785", "D-1793"):
            self.assertIn(sr.DECISIONS[i][0], ("accepted", "release-blocking"), i)
        self.assertEqual(sr.DECISIONS["D-1785"][0], "release-blocking")

    def test_open_record_of_an_unknown_kind_is_a_problem(self):
        # X-1276: DW-10's scope is read from `kind`, so an open record of a kind outside X-1237's cannot be placed
        register = self.REGISTER + [{"id": "D-900006", "status": "open", "severity": "low", "kind": "implementation"},
                                    {"id": "D-900007", "status": "open", "severity": "low"},
                                    {"id": "D-900008", "status": "fixed", "severity": "low", "kind": "implementation"}]
        _, problems, _ = self.build(register)
        self.assertEqual(sorted(p.split(" ")[0] for p in problems), ["D-900006", "D-900007"])
        self.assertTrue(all("X-1237" in p for p in problems))

    def test_fixed_record_without_a_check_is_a_problem(self):
        # X-1276: a gap fails `--check`, as an open record without a decision does
        register = self.REGISTER + [{"id": "D-900009", "status": "fixed", "severity": "critical", "fix": "a change to the lowering"}]
        doc, problems, _ = self.build(register)
        self.assertEqual(len(problems), 1)
        self.assertIn("D-900009 is fixed but names no check", problems[0])
        self.assertTrue(next(r for r in doc["reviews"] if r["defect"] == "D-900009")["gap"])

    def test_committed_review_is_well_formed(self):
        import json
        doc = json.loads((support.ROOT / "docs/delivery/safety-review.json").read_text(encoding="utf-8"))
        for r in doc["reviews"]:
            self.assertIn(r["decision"], ("fixed", "closed", "duplicate", "accepted", "release-blocking"), r["defect"])
            self.assertEqual(r["release_blocking"], r["decision"] == "release-blocking", r["defect"])
            if r["decision"] == "accepted":
                self.assertTrue(r["workaround"], r["defect"])


class Records(unittest.TestCase):
    def test_scope(self):
        self.assertTrue(sr.in_scope({"severity": "high", "status": "fixed"}))
        self.assertTrue(sr.in_scope({"severity": "low", "status": "open", "kind": "loud-refusal"}))
        self.assertFalse(sr.in_scope({"severity": "low", "status": "open", "kind": "performance"}))
        self.assertFalse(sr.in_scope({"severity": "low", "status": "fixed", "kind": "soundness"}))

    def test_fixed_names_existing_checks_only(self):
        d = {"id": "D-999999", "status": "fixed", "severity": "high", "release": "v1.0",
             "fix": "the lowering; conformance/programs/exec_test_capabilities_fresh.ft and conformance/programs/no_such_file.ft; fixture log_fields_no_authority",
             "fixtures": ["conformance/known-defects/d1480_generic_returned_closure_native.ft"]}
        r = sr.review_of(d, {})
        self.assertEqual(r["decision"], "fixed")
        self.assertEqual(r["kept_fixed_by"], ["conformance/programs/exec_test_capabilities_fresh.ft", "conformance/programs/log_fields_no_authority.ft"])
        self.assertTrue(r["reasoning"].startswith("Fixed in v1.0: "))

    def test_every_conformance_corpus_the_gate_runs_counts(self):
        # X-1276: the lock, diff, config and testing corpora and their checks keep fixes, as programs and packages do;
        # conformance's own files, the known defects' reproductions and the release results do not
        d = {"id": "D-999996", "status": "fixed", "severity": "high",
             "fixtures": ["conformance/lock/round2_check.py", "conformance/diff/identities", "conformance/config/dotenv_fresh_root.ft",
                          "conformance/testing/t3.dependencies/app", "conformance/README.md", "conformance/release/results.json",
                          "conformance/known-defects/d1480_generic_returned_closure_native.ft"]}
        self.assertEqual(sr.review_of(d, {})["kept_fixed_by"], d["fixtures"][:4])

    def test_rust_tests_count_by_file_or_by_name(self):
        # a file in a crate's tests/ is run whole by cargo test; a source file only through a test function it defines
        d = {"id": "D-999995", "status": "fixed", "severity": "high",
             "fixtures": ["compiler/crates/fortisc/tests/no_main.rs",
                          "compiler/crates/fortis-native/src/collections.rs#tests::count_past_int_max_is_a_defect",
                          "compiler/crates/fortis-native/src/collections.rs#tests::no_such_test_here",
                          "compiler/crates/fortis-types/src/diff.rs",
                          "compiler/crates/fortisc/src/main.rs"],
             "fix": "the test compiler/crates/fortis-types/tests/hole_slots.rs pins it"}
        self.assertEqual(sr.review_of(d, {})["kept_fixed_by"],
                         ["compiler/crates/fortisc/tests/no_main.rs",
                          "compiler/crates/fortis-native/src/collections.rs#tests::count_past_int_max_is_a_defect",
                          "compiler/crates/fortis-types/tests/hole_slots.rs"])

    def test_fixed_without_a_check_is_a_gap(self):
        r = sr.review_of({"id": "D-999998", "status": "fixed", "severity": "high", "fix": "a change to the lowering"}, {})
        self.assertEqual((r["kept_fixed_by"], bool(r.get("gap"))), ([], True))

    def test_citing_files_count(self):
        index = {"D-999997": ["tests/python/release_check/test_safety_review.py"]}
        r = sr.review_of({"id": "D-999997", "status": "fixed", "severity": "high", "fix": "x"}, index)
        self.assertEqual(r["kept_fixed_by"], ["tests/python/release_check/test_safety_review.py"])

    def test_duplicate_and_closed(self):
        self.assertEqual(sr.review_of({"id": "D-2", "status": "duplicate", "duplicate_of": "D-1"}, {})["decision"], "duplicate")
        self.assertEqual(sr.review_of({"id": "D-3", "status": "closed", "remaining": "No live sub-items."}, {})["reasoning"], "Closed: No live sub-items.")
        self.assertIsNone(sr.review_of({"id": "D-4", "status": "open"}, {}))

    def test_cite_index_reads_whole_ids(self):
        index = sr.cite_index()
        self.assertIn("conformance/programs/e1_generic_claim_cleanup.ft", index["D-771"])
        self.assertNotIn("conformance/programs/e1_generic_claim_cleanup.ft", index.get("D-77", []))
        self.assertTrue(all(i.startswith("conformance/packages/") and i.count("/") == 2 for v in index.values() for i in v if i.startswith("conformance/packages/")))


if __name__ == "__main__":
    unittest.main()
