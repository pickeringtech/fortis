"""DEL-44 DW-09: the plan's independent verifier refuses an accepted refusal it cannot confirm and an open
correctness defect without a review record (DW-10), and reads the producer's DW-02 counts (X-1235)."""
import importlib.util
import subprocess
import unittest

import support
import release_record as rec

path = support.ROOT / "docs/delivery/tools/release_verify.py"
if not path.exists():
    raise unittest.SkipTest("the maintainers' release verifier is absent from the public tree")
spec = importlib.util.spec_from_file_location("release_verify_under_test", path)
verify = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verify)

FIXTURE = "conformance/programs/log_fields_no_authority.ft"
FIXTURES = {"PRG-x": FIXTURE}          # the inventory DW-02 needs results for, in these tests
HEAD = subprocess.run(["git", "rev-parse", "HEAD"], cwd=support.ROOT, capture_output=True, text=True, encoding="utf-8").stdout.strip()


def results(native_status="ACCEPTED", native_observed="build-error:error[E0308]", vm_status="PASS"):
    digest = verify.fixture_digest(FIXTURE)
    base = {"id": "PRG-x", "path": FIXTURE, "commit": HEAD[:9], "sha256": digest, "expected": "accept"}
    return {"commit": HEAD[:9], "results": [dict(base, backend="interpreter", status="PASS", observed="accept"),
                                             dict(base, backend="vm", status=vm_status, observed="accept" if vm_status == "PASS" else "unbuilt"),
                                             dict(base, backend="native", status=native_status, observed=native_observed, defect="D-9")]}


def record(res, dw10_holds=True):
    """A record judging every criterion the verifier requires (X-1340): DW-02 with the recounted counts, DW-10 as
    given, the others holding (DW-08's claim is read from tier-1 reports these tests do not have: `correctness` leaves
    those problems to the DW-08 test)."""
    detail = rec.dw02_detail(res.get("commit"), HEAD, rec.dw02_counts(res["results"]))
    items = []
    for rule, label in verify.CRITERIA:
        name = label + "item" if label.endswith(" ") else label
        holds = dw10_holds if label == "DW-10 " else True
        items.append({"item": name, "rule": rule, "holds": holds, "detail": detail if label == "DW-02 " else ""})
    return {"commit": HEAD, "integrity": {"subjects": {}},
            "attestation": {"builder": "t", "produced": "t", "environment": {"host": "t"}, "invocations": ["t"]},
            "correctness": {"items": items, "releasable": all(i["holds"] for i in items)}}


DEFECTS = {"defects": [{"id": "D-9", "status": "open", "kind": "loud-refusal", "severity": "low",
                        "results": {"fixtures": ["PRG-x"], "backends": ["native"]}}]}
ACCEPTED = {"reviews": [{"defect": "D-9", "decision": "accepted"}]}


def correctness(problems):
    return [p for p in problems if p.startswith("correctness") and "readability" not in p and "registered" not in p
            and not p.startswith("correctness: DW-08 is claimed to hold while")]


class AcceptedRefusals(unittest.TestCase):
    def test_a_confirmed_refusal_verifies(self):
        res = results()
        self.assertEqual(correctness(verify.verify(record(res), res, DEFECTS, ACCEPTED, fixtures=FIXTURES)), [])

    def test_the_producers_counts_are_read(self):
        res = results(native_status="PASS", native_observed="accept")
        res["results"][2]["observed"] = "accept"
        self.assertEqual(correctness(verify.verify(record(res), res, DEFECTS, ACCEPTED, fixtures=FIXTURES)), [])

    def test_refused_when_the_vm_fails(self):
        res = results(vm_status="FAIL")
        self.assertTrue(any("is ACCEPTED but" in p for p in verify.verify(record(res), res, DEFECTS, ACCEPTED, fixtures=FIXTURES)))

    def test_refused_when_the_output_differs(self):
        res = results(native_observed="2")
        self.assertTrue(any("is ACCEPTED but" in p for p in verify.verify(record(res), res, DEFECTS, ACCEPTED, fixtures=FIXTURES)))

    def test_refused_without_the_accepted_review(self):
        res = results()
        found = verify.verify(record(res), res, DEFECTS, {"reviews": [{"defect": "D-9", "decision": "release-blocking"}]}, fixtures=FIXTURES)
        self.assertTrue(any("is ACCEPTED but" in p for p in found))


class DW10(unittest.TestCase):
    def test_open_correctness_defect_needs_a_review(self):
        res = results(native_status="PASS", native_observed="accept")
        found = verify.verify(record(res), res, DEFECTS, {"reviews": []}, fixtures=FIXTURES)
        self.assertTrue(any("D-9 (loud-refusal, open) has no DW-10 review record" in p for p in found))
        self.assertTrue(any("DW-10 is claimed to hold" in p for p in found))
        self.assertFalse(any("DW-10 is claimed to hold" in p for p in verify.verify(record(res, dw10_holds=False), res, DEFECTS, {"reviews": []}, fixtures=FIXTURES)))

    def test_high_defect_review_fits_status(self):
        res = results(native_status="PASS", native_observed="accept")
        defects = {"defects": [{"id": "D-8", "status": "open", "kind": "performance", "severity": "high"}]}
        found = verify.verify(record(res), res, defects, {"reviews": [{"defect": "D-8", "decision": "fixed"}]}, fixtures=FIXTURES)
        self.assertTrue(any("D-8 (high, open) has no release review that fits its status" in p for p in found))


class Tampering(unittest.TestCase):
    def test_every_tampering_raises_a_new_problem(self):
        res = results()
        rec_ = record(res)
        rec_["integrity"]["subjects"] = dict({x: "0" * 64 for x in verify.SUBJECTS}, **{FIXTURE: verify.digest(str(support.ROOT / FIXTURE))})
        rec_["correctness"]["items"][0]["holds"] = False
        rec_["correctness"]["releasable"] = False
        defects = {"defects": DEFECTS["defects"] + [{"id": "D-8", "status": "open", "kind": "performance", "severity": "high"}]}
        review = {"reviews": ACCEPTED["reviews"] + [{"defect": "D-8", "decision": "release-blocking"}]}
        cases = verify.tamper_tests(rec_, res, defects, review, FIXTURES)
        self.assertEqual([c["tampering"] for c in cases if not c["refused"]], [])
        self.assertGreaterEqual(len(cases), 27)
        names = " / ".join(c["tampering"] for c in cases)
        for want in ("a crash recorded as its own expectation", "a mandatory criterion's item removed", "cut to its DW-02 item",
                     "judged twice", "a required integrity subject unbound", "subjects emptied", "two spellings", "DW-08 claimed"):
            self.assertIn(want, names)

    def test_a_problem_already_there_is_not_a_refusal(self):
        res = results()
        for r in res["results"][:2]:
            r["sha256"] = "0" * 64                        # the evidence is already stale, every passing result
        rec_ = record(res)
        rec_["integrity"]["subjects"] = {FIXTURE: verify.digest(str(support.ROOT / FIXTURE))}
        cases = {c["tampering"]: c["refused"] for c in verify.tamper_tests(rec_, res, DEFECTS, ACCEPTED, FIXTURES)}
        self.assertFalse(cases["a result's fixture digest replaced"])

    def test_a_fresh_result_is_tampered_when_there_is_one(self):
        # stale evidence (results from an older commit, as before the cut's run) must not hide a replaced digest
        res = results()
        res["results"][0]["sha256"] = "0" * 64           # the first passing result is stale; the VM's is fresh
        rec_ = record(res)
        rec_["integrity"]["subjects"] = {FIXTURE: verify.digest(str(support.ROOT / FIXTURE))}
        cases = {c["tampering"]: c["refused"] for c in verify.tamper_tests(rec_, res, DEFECTS, ACCEPTED, FIXTURES)}
        self.assertTrue(cases["a result's fixture digest replaced"])


class MissingEvidence(unittest.TestCase):
    """X-1330: the fixture list is found from the tree, every fixture needs a result on every backend with a commit
    and an observation, and decisions are read, never recomputed. Each variant must be refused."""
    def found(self, res, rec_=None, fixtures=FIXTURES, defects=DEFECTS, review=ACCEPTED):
        return correctness(verify.verify(rec_ or record(res), res, defects, review, fixtures=fixtures))

    def clean(self):
        res = results(native_status="PASS", native_observed="accept")
        self.assertEqual(self.found(res), [])
        return res

    def test_an_interpreter_result_is_needed_for_a_program_too(self):
        # codex 5: VM and native rows only, for a PRG fixture
        res = self.clean()
        res["results"] = [r for r in res["results"] if r["backend"] != "interpreter"]
        self.assertTrue(any("PRG-x has no result on interpreter" in p for p in self.found(res)))

    def test_empty_results(self):
        res = self.clean()
        res["results"] = []
        found = self.found(res)
        self.assertTrue(any("hold no result" in p for p in found))
        self.assertTrue(any("DW-02 is claimed to hold" in p for p in found))

    def test_a_commit_is_resolved_never_matched_as_a_prefix(self):
        for bad in ("", "2", None, "0" * 7, "HEAD~1"):
            res = self.clean()
            for r in res["results"]:
                if bad is None:
                    r.pop("commit")
                else:
                    r["commit"] = bad
            self.assertTrue(any("not at the record's commit" in p for p in self.found(res)), bad)
        res = self.clean()
        res["results"][0]["commit"] = HEAD                  # the full id resolves to the same commit
        self.assertEqual(self.found(res), [])

    def test_the_results_name_the_records_commit(self):
        for bad in (None, "", "2"):
            res = self.clean()
            if bad is None:
                res.pop("commit")
            else:
                res["commit"] = bad
            self.assertTrue(any("release results" in p and ("no commit" in p or "not the record's commit" in p) for p in self.found(res)), bad)

    def test_a_pass_needs_an_observation(self):
        # grok 3: a PASS with neither expected nor observed
        res = self.clean()
        for f in ("expected", "observed"):
            res["results"][1].pop(f)
        found = self.found(res)
        self.assertTrue(any("has no expected" in p for p in found) and any("has no observed" in p for p in found))

    def test_a_fixture_that_does_not_exist(self):
        res = self.clean()
        for r in res["results"]:
            r["path"], r["sha256"] = "no/such/fixture-for-probe.ft", None
        found = self.found(res)
        self.assertTrue(any("names a fixture that does not exist" in p for p in found))

    def test_a_subset_run_is_not_the_release(self):
        res = self.clean()
        res["subset"] = {"rules": ["LANG-13-04"], "fixtures": []}
        self.assertTrue(any("subset run" in p for p in self.found(res)))

    def test_a_dropped_fixture_is_missed(self):
        # claude 3: the inventory comes from the tree, so a fixture with no rows at all is still required
        res = self.clean()
        found = self.found(res, fixtures=dict(FIXTURES, **{"PRG-y": "conformance/programs/eff_noalloc_ok.ft"}))
        self.assertEqual(sorted(p for p in found if "PRG-y" in p),
                         [f"correctness: PRG-y has no result on {b} (an unrun result blocks the release)" for b in ("interpreter", "native", "vm")])

    def test_a_result_for_no_linked_fixture_or_backend(self):
        res = self.clean()
        res["results"].append(dict(res["results"][0], id="PRG-z"))
        res["results"].append(dict(res["results"][0], backend="wasm"))
        found = self.found(res)
        self.assertTrue(any("PRG-z" in p and "no fixture linked" in p for p in found))
        self.assertTrue(any("'wasm'" in p and "no release backend" in p for p in found))

    def test_a_result_names_its_fixtures_path(self):
        res = self.clean()
        res["results"][2]["path"] = "conformance/programs/eff_noalloc_ok.ft"
        res["results"][2]["sha256"] = verify.fixture_digest("conformance/programs/eff_noalloc_ok.ft")
        self.assertTrue(any("not its fixture" in p for p in self.found(res)))

    def test_a_release_blocking_review_is_read(self):
        # codex 4: every item holds and the record says releasable, but an open defect's review blocks
        res = self.clean()
        defects = {"defects": DEFECTS["defects"] + [{"id": "D-8", "status": "open", "kind": "soundness", "severity": "high"}]}
        review = {"reviews": ACCEPTED["reviews"] + [{"defect": "D-8", "decision": "release-blocking", "release_blocking": True}]}
        found = self.found(res, defects=defects, review=review)
        self.assertTrue(any("releasable is True" in p and "D-8" in p for p in found))
        self.assertTrue(any("D-8 is open and reviewed release-blocking" in p for p in found))
        rec_ = record(res)
        rec_["correctness"]["releasable"], rec_["correctness"]["blocking"] = False, ["release-blocking defects: D-8"]
        self.assertEqual(self.found(res, rec_=rec_, defects=defects, review=review), [])
        # D-80 or D-8.1 named in the list is not D-8
        rec_["correctness"]["blocking"] = ["release-blocking defects: D-80, D-8.1"]
        self.assertTrue(any("D-8 is open and reviewed release-blocking" in p for p in self.found(res, rec_=rec_, defects=defects, review=review)))

    def test_an_open_security_defect_needs_a_review(self):
        # X-1331: an open security record is in DW-10's scope whatever its severity
        res = self.clean()
        defects = {"defects": DEFECTS["defects"] + [{"id": "D-7", "status": "open", "kind": "security", "severity": "medium"}]}
        self.assertTrue(any("D-7 (security, open) has no DW-10 review record" in p for p in self.found(res, defects=defects)))
        review = {"reviews": ACCEPTED["reviews"] + [{"defect": "D-7", "decision": "accepted",
                                                     "reasoning": "The recorded residual; the owner's decision of 16 November 2026 on D-1305 carries it."}]}
        self.assertEqual(self.found(res, defects=defects, review=review), [])


class Criteria(unittest.TestCase):
    """X-1340 (v1.0 review round 2, codex 6): the verifier enumerates DEL-44's criteria and the integrity subjects
    itself, and refuses a record that leaves one out or names one twice."""

    def clean(self):
        res = results(native_status="PASS", native_observed="accept")
        res["results"][2]["observed"] = "accept"
        return res

    def test_the_criteria_are_the_producers(self):
        # every item the producer writes is one of the verifier's criteria, read from release_record.py's source
        import re
        src = (support.ROOT / "conformance/tools/release_record.py").read_text(encoding="utf-8")
        written = re.findall(r'^\s*item\(\s*"([^"]+)",\s*"([^"]+)"', src, re.M)
        self.assertEqual(len(written), len(verify.CRITERIA), written)
        for name, rule in written:
            self.assertTrue(any(rule == r and name.startswith(label) for r, label in verify.CRITERIA), (name, rule))

    def test_the_subjects_are_the_producers(self):
        src = (support.ROOT / "conformance/tools/release_record.py").read_text(encoding="utf-8")
        for subject in verify.SUBJECTS:
            self.assertIn(subject.rstrip("/").split("/")[-1], src, subject)

    def test_only_dw02_is_refused(self):
        # codex 6: a record holding only DW-02, with empty subjects, declared releasable
        res = self.clean()
        rec_ = record(res)
        rec_["correctness"]["items"] = [i for i in rec_["correctness"]["items"] if i["item"].startswith("DW-02")]
        rec_["correctness"]["releasable"] = True
        found = verify.verify(rec_, res, DEFECTS, ACCEPTED, fixtures=FIXTURES)
        self.assertEqual(len([p for p in found if "the record does not judge" in p]), len(verify.CRITERIA) - 1)
        for rule in ("Programme 4.3; X-963", "DEL-44 DW-10", "PROG-PRD-23"):
            self.assertTrue(any(f"does not judge {rule}" in p for p in found), rule)
        self.assertTrue(any("releasable is True" in p and "not judged once" in p for p in found))
        self.assertEqual(len([p for p in found if "does not bind the required subject" in p]), len(verify.SUBJECTS))

    def test_each_omission_and_duplicate(self):
        res = self.clean()
        self.assertEqual(correctness(verify.verify(record(res), res, DEFECTS, ACCEPTED, fixtures=FIXTURES)), [])
        for k in range(len(verify.CRITERIA)):
            rec_ = record(res)
            gone = rec_["correctness"]["items"].pop(k)
            found = correctness(verify.verify(rec_, res, DEFECTS, ACCEPTED, fixtures=FIXTURES))
            self.assertTrue(any(f"does not judge {gone['rule']}" in p for p in found), gone)
            rec_ = record(res)
            rec_["correctness"]["items"].append(dict(rec_["correctness"]["items"][k]))
            found = correctness(verify.verify(rec_, res, DEFECTS, ACCEPTED, fixtures=FIXTURES))
            self.assertTrue(any("2 times" in p for p in found), k)
        # the right name under another rule, or the right rule under another name, judges nothing
        for change in ({"rule": "PROG-XXX-99"}, {"item": "DW-99 something"}, {"holds": "yes"}):
            rec_ = record(res)
            rec_["correctness"]["items"][0].update(change)
            self.assertTrue(correctness(verify.verify(rec_, res, DEFECTS, ACCEPTED, fixtures=FIXTURES)), change)

    def test_subjects_bound_once(self):
        subjects = {x: "0" * 64 for x in verify.SUBJECTS}
        self.assertEqual(verify.subject_problems(subjects), [])
        for drop in verify.SUBJECTS:
            self.assertEqual(verify.subject_problems({k: v for k, v in subjects.items() if k != drop}),
                             [f"integrity: the record does not bind the required subject {drop}"])
        for twin in ("./reference/matrix.json", "reference/matrix.json/", "reference//matrix.json"):
            self.assertTrue(any("twice" in p for p in verify.subject_problems(dict(subjects, **{twin: "0" * 64}))), twin)
        self.assertEqual(verify.subject_problems(None), ["integrity: the record binds no subjects"])

    def test_duplicate_keys(self):
        self.assertEqual(verify.duplicate_keys('{"a": 1, "b": {"c": 1, "c": 2}, "a": 3}'), ["c", "a"])
        self.assertEqual(verify.duplicate_keys('{"a": [{"a": 1}]}'), [])

    def test_a_crash_is_never_passed(self):
        for status in ("PASS", "ACCEPTED"):
            res = self.clean()
            res["results"][1].update(status=status, expected="crash: signal 11", observed="crash: signal 11")
            self.assertTrue(any("records a crash" in p for p in verify.verify(record(res), res, DEFECTS, ACCEPTED, fixtures=FIXTURES)), status)

    def test_dw08_is_read_from_the_reports(self):
        import json
        import os
        import tempfile
        os.makedirs(support.ROOT / "build" / "tests", exist_ok=True)
        steps = lambda *skips: [{"step": n, "status": "skipped" if n in [s[0] for s in skips] else "pass",
                                 "tail": [dict(skips).get(n, "")]} for n in ("unit", "lock", "cargo-test")]
        build = {"mode": "build", "verdict": "PASS", "checks": [{"check": c, "status": "pass"} for c in ("cargo-build", "cargo-test")]}
        cases = (({}, True), ({"linux-x86_64": steps(("unit", ""))}, False),
                 ({"linux-x86_64": steps(("lock", "quick tier: the lockfile check"))}, False),
                 ({"linux-arm64": steps(("lock", "quick tier: the lockfile check"))}, True),
                 ({"linux-arm64": steps(("lock", "platform win32: x"))}, False), ({"linux-arm64": steps(("lock", ""))}, False),
                 ({"macos-arm64": dict(build, verdict="FAIL")}, False), ({"macos-arm64": dict(build, mode="quick")}, False),
                 ({"macos-arm64": dict(build, checks=build["checks"][:1])}, False), ({"macos-arm64": {"steps": steps()}}, False))
        for change, ok in cases:
            with tempfile.TemporaryDirectory(dir=support.ROOT / "build" / "tests") as tmp:
                os.makedirs(os.path.join(tmp, "build", "tier1"))
                for host in verify.TIER1:
                    with open(os.path.join(tmp, "build", "tier1", host + ".json"), "w", encoding="utf-8", newline="") as fh:
                        shown = change.get(host, build if host == "macos-arm64" else steps())
                        json.dump(shown if isinstance(shown, dict) else {"steps": shown}, fh)
                self.assertEqual(verify.dw08_problems(tmp) == [], ok, change)
            with tempfile.TemporaryDirectory(dir=support.ROOT / "build" / "tests") as tmp:
                self.assertEqual(len(verify.dw08_problems(tmp)), 3)


class SecurityResidual(unittest.TestCase):
    """X-1340 (grok 6): the verifier accepts an open security record only as D-1305's recorded residual race."""

    def test_only_the_residual_is_accepted(self):
        res = results(native_status="PASS", native_observed="accept")
        res["results"][2]["observed"] = "accept"
        defects = {"defects": DEFECTS["defects"] + [{"id": "D-7", "status": "open", "kind": "security", "severity": "high"}]}
        good = "The recorded residual race of the strongest std-only form; the owner's decision of 16 November 2026 on D-1305 carries it."
        for reason, ok in ((good, True), ("Inconvenient; accepted.", False), ("The recorded residual race.", False), ("", False)):
            review = {"reviews": ACCEPTED["reviews"] + [{"defect": "D-7", "decision": "accepted", "reasoning": reason}]}
            found = [p for p in verify.verify(record(res), res, defects, review, fixtures=FIXTURES) if "D-7" in p]
            self.assertEqual(found == [], ok, (reason, found))


class Inventory(unittest.TestCase):
    def test_found_from_the_tree_as_the_producer_finds_it(self):
        # the verifier's own reading of DEL-44's fixture list agrees with the producer's, sharing no code
        import release_results
        mine = verify.linked_fixtures()
        theirs = {fid: e[0] for fid, e in release_results.linked().items()}
        self.assertEqual(mine, theirs)
        self.assertIn("PRG-log_fields_no_authority", mine)
        self.assertTrue(any(f.startswith("PKG-") for f in mine))

    def test_a_kit_program_is_its_groups(self):
        for p in verify.linked_fixtures().values():
            if p.startswith("conformance/programs/"):
                self.assertNotIn("import fortis.http", (support.ROOT / p).read_text(encoding="utf-8"), p)


if __name__ == "__main__":
    unittest.main()
