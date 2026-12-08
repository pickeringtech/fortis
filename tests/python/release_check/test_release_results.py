"""DEL-44 DW-02: the release results' fixture reading, native judgement of modules without an entry point, and the
KNOWN and ACCEPTED classes (the owner's Q5 for v1.0, X-1235)."""
import unittest

import support  # noqa: F401  (puts conformance/tools on the path)
import release_results as rr


def row(fid, backend, status="PASS", observed="accept", path="conformance/programs/p.ft"):
    return {"id": fid, "path": path, "backend": backend, "status": status, "observed": observed, "expected": "accept"}


class ProgramEntry(unittest.TestCase):
    def test_execute_trace_first_reads_the_execute_line(self):
        src = "// execute-trace: launch a#1|join a#1\n// execute: end\n// covers: LANG-12-03\n"
        self.assertEqual(rr.program_entry("p.ft", src), ("p.ft", "execute", [], [], "end"))

    def test_execute_first(self):
        self.assertEqual(rr.program_entry("p.ft", "// execute: 1|2\n")[1:], ("execute", [], [], "1|2"))

    def test_reject_codes_and_marked_lines(self):
        src = "// reject: E-TYP-040, E-OWN-001\nfunc f() {\n  g()  // reject: E-TYP-040 — why\n}\n"
        path, verdict, codes, marked, expected = rr.program_entry("p.ft", src)
        self.assertEqual((verdict, codes, marked, expected), ("reject", ["E-OWN-001", "E-TYP-040"], [(3, "E-TYP-040")], None))

    def test_no_marker_is_accept(self):
        self.assertEqual(rr.program_entry("p.ft", "func main() {}\n")[1], "accept")

    def test_kit_import(self):
        for core in ("prelude", "text", "host", "config", "security"):
            self.assertIsNone(rr.KIT_IMPORT.search(f"import fortis.{core} {{ X }}\n"), core)
        self.assertIsNotNone(rr.KIT_IMPORT.search("import fortis.http.server { get }\n"))
        self.assertIsNotNone(rr.KIT_IMPORT.search("  import fortis.data { Model }\n"))
        self.assertIsNone(rr.KIT_IMPORT.search("import fortis.hostile { X }\n".replace("hostile", "host")))


class Selection(unittest.TestCase):
    def test_select_by_rule_and_id(self):
        fixtures = {"PRG-log_fields_no_authority": ("conformance/programs/log_fields_no_authority.ft", "accept", [], [], None),
                    "PRG-exec_test_capabilities_fresh": ("conformance/programs/exec_test_capabilities_fresh.ft", "execute", [], [], "4 passed, 0 failed")}
        self.assertEqual(list(rr.select(fixtures, rules=["LANG-13-04"])), ["PRG-log_fields_no_authority"])
        self.assertEqual(list(rr.select(fixtures, ids=["PRG-exec_test_capabilities_fresh"])), ["PRG-exec_test_capabilities_fresh"])
        self.assertEqual(rr.select(fixtures), fixtures)

    def test_every_gap_rule_has_accept_reject_and_execute_fixtures(self):
        # the DW-02 gaps of v1.0 (stream R): each rule that had no VM or native result has all three kinds linked
        linked = rr.linked()
        for rule in ("LANG-13-04", "LANG-14-06"):
            kinds = {e[1] for e in rr.select(linked, rules=[rule]).values()}
            self.assertEqual(kinds, {"accept", "reject", "execute"}, rule)

    def test_every_core_rule_of_v09_and_v10_has_all_three_kinds(self):
        # the DW-02 gaps at the refreshed v1.0 batch (stream R2, X-1276)
        linked = rr.linked()
        for rule in ("LANG-04-09", "LANG-04-10", "LANG-04-11", "LANG-10-07"):
            kinds = {e[1] for e in rr.select(linked, rules=[rule]).values()}
            self.assertEqual(kinds, {"accept", "reject", "execute"}, rule)

    def test_a_package_refused_on_standard_error_is_refused_natively(self):
        # `fortisc build` writes a package manifest's refusal record to standard error, a module's to standard output
        # (D-1878); the native judgement reads both
        from unittest.mock import patch
        record = '{"code": "E-NAM-001", "line": 6, "column": 1, "severity": "error", "file": "project.yaml"}'

        def fake(cmd, timeout=600, **kw):
            return (1, "", record) if "build" in cmd else (1, record, "")
        entry = rr.linked()["PKG-edition.twice"]
        with patch.object(rr, "run", fake):
            rows = {r["backend"]: r for r in rr.one("PKG-edition.twice", entry, "0000000")}
        self.assertEqual(rows["native"]["observed"], "reject:E-NAM-001")
        self.assertEqual(rows["native"]["status"], "PASS")

    def judged(self, fid, outputs):
        """The rows of one fixture, each command answered by the first (word in its arguments, answer) that matches."""
        from unittest.mock import patch

        def fake(cmd, timeout=600, **kw):
            return next(answer for word, answer in outputs if word in cmd)
        with patch.object(rr, "run", fake):
            return {r["backend"]: r for r in rr.one(fid, rr.linked()[fid], "0000000")}

    def test_a_plan_refusal_with_no_marked_line_is_a_refusal(self):
        # D-2176: the run's records come on standard error (D-906) and the VM's on standard error beside its
        # `observed:` line; a build-time code the header declares without a marked line was judged `accept`
        record = '{"code": "E-EFF-030", "line": 4, "column": 1, "severity": "error"}'
        rows = self.judged("PRG-e2_plan_observe_empty", [
            ("run", (1, "", record + "\np.ft: the plan conflicts with a claim; not run\n")),
            ("vm", (1, "=== p.ft\nobserved: refused:E-EFF-030\n", record + "\n")),
            ("build", (1, record + "\n", ""))])
        self.assertEqual({be: (r["status"], r["observed"]) for be, r in rows.items()},
                         {be: ("PASS", "reject:E-EFF-030") for be in ("interpreter", "vm", "native")})

    def test_a_vm_refusal_needs_its_record(self):
        rows = self.judged("PRG-e2_plan_observe_empty", [
            ("run", (1, "", "")), ("vm", (1, "=== p.ft\nobserved: refused:E-EFF-030\n", "")), ("build", (1, "", ""))])
        self.assertEqual(rows["vm"]["status"], "FAIL")

    def test_a_fault_only_the_tests_hold_is_judged_with_them_natively(self):
        # D-2176: a program's build leaves its tests out (D-893), so native code is judged by its test harness
        record = '{"code": "E-EFF-010", "line": 10, "column": 3, "severity": "error"}\n'
        rows = self.judged("PRG-auth_main_from_test", [
            ("--tests", (1, "=== p.ft\nobserved: refused:E-EFF-010\n", record)),
            ("build", (0, '{"binary": "p", "kind": "build"}\n', "")),
            ("check", (1, record, ""))])
        self.assertEqual((rows["native"]["status"], rows["native"]["observed"]), ("PASS", "reject:E-EFF-010"))
        self.assertIn("native --tests", rows["native"]["command"])
        built = self.judged("PRG-auth_main_from_test", [
            ("--tests", (0, "evidence: rustc=generated_checked\nobserved: 1 passed, 0 failed\n", "")),
            ("build", (0, '{"binary": "p", "kind": "build"}\n', "")),
            ("check", (1, record, ""))])
        self.assertEqual(built["native"]["status"], "FAIL")

    def test_holds_tests(self):
        import os
        self.assertTrue(rr.holds_tests(os.path.join(rr.ROOT, "conformance", "programs", "auth_main_from_test.ft")))
        self.assertTrue(rr.holds_tests(os.path.join(rr.ROOT, "conformance", "packages", "architecture.property-local")))
        self.assertFalse(rr.holds_tests(os.path.join(rr.ROOT, "conformance", "programs", "e2_plan_observe_empty.ft")))

    def test_packages_declare_codes(self):
        fx = rr.linked()["PKG-bad.facts.core"]
        self.assertEqual((fx[1], fx[2]), ("reject", ["E-NAM-001", "E-OWN-002", "E-TYP-040"]))


class Harness(unittest.TestCase):
    REFUSED = '{"code": "E-NAM-001", "line": 3, "column": 1, "severity": "error"}\n=== p.ft\nobserved: refused:E-NAM-001\n'
    BUILT = "audit: clones 0\nevidence: ir_validator=validated rustc=generated_checked unsafe_code=forbidden\nobserved: 0 passed, 1 failed\n"

    def test_refusal_codes(self):
        self.assertEqual(rr.judge_harness(self.REFUSED, 0, "reject", ["E-NAM-001"], []), "reject:E-NAM-001")

    def test_reject_not_refused(self):
        self.assertEqual(rr.judge_harness(self.BUILT, 0, "reject", ["E-NAM-001"], []), "accept")

    def test_accept_built_with_tests_run(self):
        self.assertEqual(rr.judge_harness(self.BUILT, 0, "accept", [], []), "accept")

    def test_accept_not_built(self):
        self.assertTrue(rr.judge_harness("observed: build-error:error[E0308]\n", 0, "accept", [], []).startswith("unbuilt: "))

    def test_no_entry(self):
        self.assertTrue(rr.NO_ENTRY.search("p.ft: not built: no main"))
        self.assertTrue(rr.NO_ENTRY.search("pkg: not built: the manifest names no entry module"))
        self.assertFalse(rr.NO_ENTRY.search("p.ft: not built: rustc failed"))


class Classify(unittest.TestCase):
    DEFECT = {"id": "D-9", "status": "open", "release_blocking": False, "results": {"fixtures": ["PRG-p"], "backends": ["native"]}}
    ACCEPTED = {"D-9": {"decision": "accepted"}}

    def rows(self, native="build-error:error[E0308]: mismatched types", vm="PASS"):
        return [row("PRG-p", "interpreter"), row("PRG-p", "vm", vm), row("PRG-p", "native", "FAIL", native)]

    def test_loud_native_refusal_accepted(self):
        rows = self.rows()
        self.assertEqual(rr.classify(rows, [self.DEFECT], self.ACCEPTED, interp={}), [])
        self.assertEqual((rows[2]["status"], rows[2]["defect"]), ("ACCEPTED", "D-9"))

    def test_wrong_output_is_never_accepted(self):
        rows = self.rows(native="2")
        self.assertEqual(len(rr.classify(rows, [self.DEFECT], self.ACCEPTED, interp={})), 1)

    def test_vm_failure_is_never_accepted(self):
        rows = self.rows(vm="FAIL")
        self.assertEqual({r["backend"] for r in rr.classify(rows, [self.DEFECT], self.ACCEPTED, interp={})}, {"vm", "native"})

    def test_needs_the_accepted_review(self):
        rows = self.rows()
        self.assertEqual(len(rr.classify(rows, [self.DEFECT], {"D-9": {"decision": "release-blocking"}}, interp={})), 1)

    def test_release_blocking_is_known(self):
        rows = self.rows(native="2")
        self.assertEqual(rr.classify(rows, [dict(self.DEFECT, release_blocking=True)], {}, interp={}), [])
        self.assertEqual(rows[2]["status"], "KNOWN")

    def test_fixed_defect_names_nothing(self):
        rows = self.rows()
        self.assertEqual(len(rr.classify(rows, [dict(self.DEFECT, status="fixed")], self.ACCEPTED, interp={})), 1)

    def test_execute_program_reads_the_interpreters_result(self):
        rows = [row("PRG-p", "vm", observed="1"), row("PRG-p", "native", "FAIL", "build-error:E0308", path="conformance/programs/exec_test_capabilities_fresh.ft")]
        rows[0]["path"] = rows[1]["path"]
        digest = rr.sha(rows[1]["path"])
        self.assertEqual(rr.classify(rows, [self.DEFECT], self.ACCEPTED, interp={rows[1]["path"]: {"status": "PASS", "sha256": digest}}), [])
        rows[1]["status"] = "FAIL"
        self.assertEqual(len(rr.classify(rows, [self.DEFECT], self.ACCEPTED, interp={rows[1]["path"]: {"status": "PASS", "sha256": "0"}})), 1)

    def test_loud(self):
        for o in ("build-error:error[E0308]", "unbuilt: rustc", "reject:E-INT-002", "reject-other:E-INT-001,E-INT-002"):
            self.assertTrue(rr.LOUD.search(o), o)
        for o in ("1|2", "reject:E-TYP-040", "no run", "accept", "reject:E-INT-002,E-TYP-040"):
            self.assertFalse(rr.LOUD.search(o), o)


class Crashes(unittest.TestCase):
    """X-1330: every command's exit status is kept, and a crash is a failure whatever it printed (codex 3: a checker
    crash injected at both checker boundaries passed on all three backends)."""
    FIXTURE = "PRG-eff_noalloc_ok"
    RECORD = '{"code": "E-TYP-040", "line": 3, "column": 1, "severity": "error"}'

    def rows(self, fake, fid=None):
        from unittest.mock import patch
        fid = fid or self.FIXTURE
        entry = rr.linked()[fid]
        with patch.object(rr, "run", fake):
            return {r["backend"]: r for r in rr.one(fid, entry, "0000000")}

    def healthy(self, cmd, timeout=900, **kw):
        if "syntax" in cmd:
            return 0, f"{cmd[-1]}\tok\tmodule\n", ""
        if "build" in cmd:
            return 0, "", ""
        return 0, "", ""

    def test_healthy_runs_pass(self):
        rows = self.rows(self.healthy)
        self.assertEqual({b: r["status"] for b, r in rows.items()}, {"interpreter": "PASS", "vm": "PASS", "native": "PASS"})

    def test_a_checker_crash_is_never_an_acceptance(self):
        # each of these at the check boundary: a signal, a panic, a usage error, the toolchain's internal defect, the
        # deadline, a traceback (exit 1 and no record), and exit 0 with an error record
        for status, out, err, want in ((-11, "", "checker crashed", "crash: signal 11"), (101, "", "thread 'main' panicked", "crash: exit 101"),
                                       (2, "", "usage", "crash: exit 2"), (4, "", "internal", "crash: exit 4"),
                                       (None, "", "no result within its 900 s deadline", "crash: no result"),
                                       (1, "", "Traceback (most recent call last):", "crash: exit 1 without an error record"),
                                       (0, self.RECORD, "", "crash: exit 0 with error records")):
            def fake(cmd, timeout=900, **kw):
                return (status, out, err) if "check" in cmd else self.healthy(cmd)
            rows = self.rows(fake)
            for b in ("interpreter", "vm"):
                self.assertEqual(rows[b]["status"], "FAIL", (status, b))
                self.assertTrue(rows[b]["observed"].startswith(want), (status, b, rows[b]["observed"]))

    def test_a_crash_with_an_observation_is_still_a_crash(self):
        # a VM or native run ended by a signal or a panic, after printing an `observed:` line
        prog = "PRG-exec_test_capabilities_fresh"
        for status, want in ((-6, "crash: signal 6"), (101, "crash: exit 101"), (5, "crash: exit 5")):
            def fake(cmd, timeout=900, **kw):
                if "vm" in cmd or "native" in cmd:
                    return status, "observed: 4 passed, 0 failed\n", "boom"
                return self.healthy(cmd)
            rows = self.rows(fake, prog)
            for b in ("vm", "native"):
                self.assertTrue(rows[b]["observed"].startswith(want), (b, rows[b]["observed"]))
                self.assertEqual(rows[b]["status"], "FAIL")

    def test_a_programs_own_statuses_are_observations(self):
        # LR 10.8: a program run may end with 1, 2 or 3; those are the program's, not a crash
        for status in (1, 2, 3):
            self.assertIsNone(rr.crash(status, "", rr.RUN_STATUSES), status)
            self.assertEqual(rr.run_observed(status, "observed: x\n", ""), "x")

    def test_a_native_build_crash_is_not_a_loud_refusal(self):
        def fake(cmd, timeout=900, **kw):
            return (-9, "", "killed") if "build" in cmd else self.healthy(cmd)
        native = self.rows(fake)["native"]
        self.assertTrue(native["observed"].startswith("crash: signal 9"))
        self.assertFalse(rr.LOUD.search(native["observed"]))

    def test_a_mir_crash(self):
        def fake(cmd, timeout=900, **kw):
            return (-11, "", "segfault") if "mir" in cmd else self.healthy(cmd)
        self.assertTrue(self.rows(fake)["vm"]["observed"].startswith("crash: signal 11"))

    def test_a_syntax_crash_is_never_an_acceptance(self):
        # codex 3 (v1.0 round 2): `fortisc syntax`, whose answer decides whether an accepted module is built to IR,
        # crashed or answered nothing usable; each must fail the VM's row, never pass it without `mir` (X-1340)
        bad = ((-11, "", "syntax crashed", "crash: signal 11"), (101, "", "panicked", "crash: exit 101"), (2, "", "usage", "crash: exit 2"),
               (1, "", "", "crash: exit 1"), (None, "", "no result within its 900 s deadline", "crash: no result"),
               (0, "", "", "crash: fortisc syntax gave no answer"), (0, "x\tok\tmodule\n", "", "crash: fortisc syntax gave no answer"),
               (0, "{path}\tok\tmodule\n{path}\tok\tmodule\n", "", "crash: fortisc syntax gave no answer"),
               (0, "{path}\tok\tprogram\n", "", "crash: fortisc syntax gave no answer"),
               (0, "{path}\tok\n", "", "crash: fortisc syntax gave no answer"),
               (0, "{path}\tok\tmodule\n{path}\tINVALID-RECORD\tno code\n", "", "crash: fortisc syntax gave no answer"),
               (0, "{path}\tE-SYN\t3:1\tmodule\n", "", "crash: fortisc syntax gave no answer"))
        path = rr.linked()[self.FIXTURE][0]
        for status, out, err, want in bad:
            def fake(cmd, timeout=900, **kw):
                return (status, out.format(path=path), err) if "syntax" in cmd else self.healthy(cmd)
            rows = self.rows(fake)
            self.assertEqual(rows["vm"]["status"], "FAIL", (status, out))
            self.assertTrue(rows["vm"]["observed"].startswith(want), (status, out, rows["vm"]["observed"]))
            self.assertEqual(rows["vm"]["command"], f"fortisc syntax {path}")

    def test_a_statements_form_is_judged_by_check_alone(self):
        path = rr.linked()[self.FIXTURE][0]
        for out in ("{path}\tok\tstatements\n", "{path}\tE-SYN-001\t3:1\tstatements\n"):
            def fake(cmd, timeout=900, **kw):
                return (0, out.format(path=path), "") if "syntax" in cmd else self.healthy(cmd)
            self.assertEqual(self.rows(fake)["vm"]["status"], "PASS", out)

    def test_a_syntax_crash_on_a_fragment_fails_every_backend(self):
        # a corpus block judged in its context: the form decides the context, so no backend judged it
        from unittest.mock import patch
        entry = ("conformance/corpus/LR-10.3-01.ft", "accept", [], [], None)
        for status, out in ((-11, ""), (0, ""), (0, "elsewhere.ft\tok\tmodule\n")):
            def fake(cmd, timeout=900, **kw):
                return (status, out, "boom") if "syntax" in cmd else self.healthy(cmd)
            with patch.object(rr, "run", fake):
                rows = {r["backend"]: r for r in rr.one("LR-10.3-01", entry, "0000000")}
            self.assertEqual({b: r["status"] for b, r in rows.items()}, {"interpreter": "FAIL", "vm": "FAIL", "native": "FAIL"}, (status, out))
            self.assertTrue(all(r["observed"].startswith("crash: ") for r in rows.values()))

    def test_syntax_form_reads_the_real_answer(self):
        path = "conformance/programs/eff_noalloc_ok.ft"
        if rr.os.path.exists(rr.FORTISC):
            self.assertEqual(rr.syntax_form(path), ("module", None))
            form, bad = rr.syntax_form("no/such/file-for-probe.ft")
            self.assertIsNone(form)
            self.assertTrue(bad.startswith("crash: exit 2"), bad)

    def test_a_build_that_succeeds_with_an_error_record_is_a_crash(self):
        # grok 3 (v1.0 round 2): `fortisc build` exits 0 and prints an error record
        def fake(cmd, timeout=900, **kw):
            return (0, '{"severity":"error","code":"E-BOGUS","line":1,"column":1,"message":"injected"}', "") if "build" in cmd else self.healthy(cmd)
        native = self.rows(fake)["native"]
        self.assertEqual((native["status"], native["observed"]), ("FAIL", "crash: exit 0 with error records E-BOGUS"))
        rows = self.rows(fake, "PRG-arith_checked_ok")
        self.assertEqual(rows["native"]["observed"], "crash: exit 0 with error records E-BOGUS")

    def test_the_deadline_is_kept(self):
        import sys
        code, out, err = rr.run([sys.executable, "-c", "import time; time.sleep(5)"], timeout=0.5)
        self.assertIsNone(code)
        self.assertIn("deadline", err)


class InterpreterRow(unittest.TestCase):
    """X-1330: an execute program's interpreter row is execute_check.py's result only at this commit, on this text."""
    PATH = "conformance/programs/exec_test_capabilities_fresh.ft"

    def resolve(self, c):
        return {"abc1234": "A" * 40, "abc1234ff": "A" * 40, "def5678": "B" * 40}.get(c)

    def row(self, ex):
        digest = rr.sha(self.PATH)
        interp = {self.PATH: dict({"sha256": digest, "commit": "abc1234ff", "status": "PASS", "observed": "4 passed, 0 failed"}, **ex)} if ex is not None else {}
        return rr.interpreter_row("PRG-p", self.PATH, digest, "abc1234", "4 passed, 0 failed", interp=interp, resolve=self.resolve)

    def test_copied_at_this_commit(self):
        r = self.row({})
        self.assertEqual((r["status"], r["observed"], r["backend"], r["commit"]), ("PASS", "4 passed, 0 failed", "interpreter", "abc1234"))

    def test_refused_otherwise(self):
        for ex, want in (({"commit": "def5678"}, "at this commit"), ({"commit": ""}, "at this commit"), ({"commit": "2"}, "at this commit"),
                         ({"sha256": "0" * 64}, "as it is now"), ({"observed": None}, "no observation"), (None, "has none"),
                         ({"status": "FAIL"}, None), ({"observed": "3 passed, 1 failed"}, None)):
            r = self.row(ex)
            self.assertEqual(r["status"], "FAIL", ex)
            if want:
                self.assertIn(want, r["observed"], ex)


if __name__ == "__main__":
    unittest.main()
