from contextlib import redirect_stdout
import copy
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import gate
import ci_plan
from support import ROOT
import unit_check


class Gate(unittest.TestCase):
    def test_quick_includes_units_and_cargo(self):
        steps = gate.tier_steps("quick")
        self.assertEqual(steps[0][0], "unit")
        self.assertIn("cargo-test", [s[0] for s in steps])
        self.assertTrue(gate.python_only("unit"))

    def test_units_never_run_in_shards(self):
        for tier, n, py, build in (("quick", 14, 3, 100), ("full", 10, 1, 0)):
            for selected in (None, ["unit"], ["unit", "syntax", "plan"]):
                with self.subTest(tier=tier, selected=selected):
                    shards = gate.plan_shards(tier, n, py, build, selected)
                    self.assertFalse(any(name == "unit" for shard in shards for name, _, _, _ in shard))
                    self.assertFalse(any(name in gate.BUILD_STEPS for shard in shards for name, _, _, _ in shard))

    def test_local_units_run_once_before_other_steps(self):
        for jobs in (1, 4):
            calls = []
            def run(tree, name, cmd, minutes, cores=None):
                calls.append(name)
                return {"step": name, "status": "pass", "seconds": 0, "tail": []}
            with self.subTest(jobs=jobs), tempfile.TemporaryDirectory() as tmp, \
                    patch.object(gate, "run_step", side_effect=run), redirect_stdout(io.StringIO()):
                self.assertEqual(gate.main(["--tree", tmp, "--tier", "quick", "--jobs", str(jobs),
                                            "--only", "unit,hygiene,syntax"]), 0)
            self.assertEqual(calls, ["unit", "hygiene", "syntax"])

    def test_workflows_run_units_once_before_expensive_jobs(self):
        # Read just the workflow's job boundaries; no third-party YAML dependency.
        import re
        for file, owner in (("ci.yml", "plan"), ("release.yml", "unit")):
            workflow = (ROOT / ".github/workflows" / file).read_text(encoding="utf-8")
            sections = re.split(r"^  ([\w-]+):\n", workflow, flags=re.M)
            jobs = dict(zip(sections[1::2], sections[2::2]))
            with self.subTest(file=file):
                # the release workflow runs them once more in the exported public tree, which is another tree
                runs = [job for job, body in jobs.items() if "--only unit" in body and job != "public-tree"]
                self.assertEqual(runs, [owner])
                self.assertNotIn("conformance/tools/unit_check.py", workflow)
                # a pull request's jobs wait for them; a release's start together, to end within 30 minutes (X-1349)
                for job in ("build", "rust-tests", "checks-python", "checks", "coverage") if file == "ci.yml" else ():
                    self.assertRegex(jobs[job], rf"(?m)^    needs: (?:{owner}|\[[^\n]*\b{owner}\b[^\n]*\])$")
                self.assertIn("--unit-report", workflow)
                self.assertIn("name: gate-unit", jobs[owner])
                self.assertIn("if: always()", jobs[owner])

    def test_unit_failure_stops_sequential_and_parallel_gate(self):
        for jobs in (1, 4):
            calls = []
            def run(tree, name, cmd, minutes, cores=None):
                calls.append(name)
                return {"step": name, "command": cmd, "status": "fail (exit 1)", "seconds": 0, "tail": ["broken unit"]}
            with self.subTest(jobs=jobs), tempfile.TemporaryDirectory() as tmp:
                report = Path(tmp) / "gate.json"
                with patch.object(gate, "run_step", side_effect=run), redirect_stdout(io.StringIO()):
                    code = gate.main(["--tree", tmp, "--tier", "quick", "--jobs", str(jobs),
                                      "--only", "unit,hygiene", "--json", str(report)])
                self.assertEqual(code, 1)
                self.assertEqual(calls, ["unit"])
                data = json.loads(report.read_text(encoding="utf-8"))
                self.assertEqual(data["verdict"], "FAIL")
                self.assertEqual(data["steps"][1]["status"], "not run (unit failed)")


class UnitReport(unittest.TestCase):
    def reports(self, tier, planned):
        plan = ci_plan.plan(["tests/new.py"]) if planned else None
        n, py = (plan["shards"], plan["py_shards"]) if plan else (10, 1)
        shards = gate.plan_shards(tier, n, py, selected=plan["steps"] if plan else None)
        reports = [{"tier": tier, "commit": "same", "verdict": "PASS", "shard": f"{i}/{n}",
                    "steps": [{"step": nm, "status": "pass", "seconds": 1, "role": role}
                              for nm, _, _, role in shard]} for i, shard in enumerate(shards, 1)]
        if plan:
            for report in reports:
                report["plan"] = plan
        unit = {"tier": tier, "commit": "same", "verdict": "PASS",
                "steps": [{"step": "unit", "status": "pass", "seconds": 42}]}
        return reports, unit, plan

    def combine(self, reports, unit, plan):
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()):
            paths = []
            for i, report in enumerate(reports):
                path = Path(tmp, f"shard-{i}.json")
                path.write_text(json.dumps(report), encoding="utf-8", newline="")
                paths.append(str(path))
            return gate.combine(paths, plan, unit)[0]

    def test_combine_requires_one_passing_unit_result_from_same_commit_and_tier(self):
        for tier, planned in (("quick", True), ("quick", False), ("full", False)):
            reports, good, plan = self.reports(tier, planned)
            self.assertEqual(self.combine(reports, good, plan), "PASS")
            for fault in ("missing", "failed", "timeout", "skipped", "empty", "duplicate", "extra",
                          "verdict", "tier", "commit", "no_commit", "shard", "prerequisite"):
                unit = copy.deepcopy(good)
                if fault == "missing":
                    unit = None
                elif fault in ("failed", "timeout", "skipped"):
                    unit["steps"][0]["status"] = fault
                elif fault == "empty":
                    unit["steps"] = []
                elif fault in ("duplicate", "extra"):
                    unit["steps"].append({"step": "unit" if fault == "duplicate" else "syntax", "status": "pass", "seconds": 1})
                elif fault == "verdict":
                    unit["verdict"] = "FAIL"
                elif fault == "tier":
                    unit["tier"] = "full" if tier == "quick" else "quick"
                elif fault == "commit":
                    unit["commit"] = "old"
                elif fault == "no_commit":
                    unit.pop("commit")
                elif fault == "shard":
                    unit["shard"] = "1/1"
                elif fault == "prerequisite":
                    unit["steps"][0]["role"] = "prerequisite"
                with self.subTest(tier=tier, planned=planned, fault=fault):
                    self.assertEqual(self.combine(reports, unit, plan), "FAIL")

    def test_combine_rejects_units_repeated_in_a_shard(self):
        reports, unit, plan = self.reports("quick", True)
        for role in ("own", "prerequisite"):
            repeated = copy.deepcopy(reports)
            repeated[0]["steps"].append({"step": "unit", "status": "pass", "seconds": 42, "role": role})
            with self.subTest(role=role):
                self.assertEqual(self.combine(repeated, unit, plan), "FAIL")

    def test_combine_cli_carries_unit_evidence_into_report(self):
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()):
            reports, unit, plan = self.reports("quick", True)
            shard, source, combined = (Path(tmp, name + ".json") for name in ("shard", "unit", "combined"))
            shard.write_text(json.dumps(reports[0]), encoding="utf-8", newline="")
            source.write_text(json.dumps(unit), encoding="utf-8", newline="")
            args = ["--tier", "quick", "--ci-plan", json.dumps(plan), "--combine", str(shard), "--json", str(combined)]
            self.assertEqual(gate.main(args), 1)
            self.assertEqual(gate.main(args + ["--unit-report", str(source)]), 0)
            self.assertEqual(json.loads(combined.read_text(encoding="utf-8"))["unit"], unit)
            source.write_text('{"tier":', encoding="utf-8", newline="")
            self.assertEqual(gate.main(args + ["--unit-report", str(source)]), 1)
            source.unlink()
            self.assertEqual(gate.main(args + ["--unit-report", str(source)]), 1)


class Runner(unittest.TestCase):
    def run_suite(self, make):
        """Run the suite MAKE builds in this process and across two forked workers; both must agree. A suite built in
        memory has no module a spawned worker could load by name, so where the host cannot fork it runs serially only
        (the spawned path is tested over a real module in test_tier1).

        A suite empties itself as it runs, so each mode gets a fresh one."""
        outcomes = []
        forks = "fork" in unit_check.multiprocessing.get_all_start_methods()
        for jobs in (("1", "2") if forks else ("1",)):
            out = io.StringIO()
            # a suite made here writes nothing to a host's progress file (FORTIS_UNIT_PROGRESS, tier1.py)
            with patch.object(unit_check.unittest.defaultTestLoader, "discover", return_value=make()), \
                    patch.object(unit_check, "start_method", return_value="fork"), \
                    patch.dict("os.environ", {"FORTIS_UNIT_PROGRESS": ""}):
                with redirect_stdout(out), patch("sys.stderr", new=io.StringIO()):
                    code = unit_check.main(["--json", "--jobs", jobs])
            report = json.loads(out.getvalue())
            outcomes.append((code, {k: v for k, v in report.items() if k not in ("jobs", "seconds")}))
        self.assertEqual(outcomes[0], outcomes[-1], "serial and parallel runs disagree")
        return outcomes[0]

    def test_modules_run_whole_in_one_worker(self):
        class First(unittest.TestCase):
            def test_a(self): pass
            def test_b(self): pass
        class Second(unittest.TestCase):
            def test_c(self): pass
        First.__module__, Second.__module__ = "big", "small"
        loader = unittest.TestLoader()
        suite = unittest.TestSuite([loader.loadTestsFromTestCase(Second), loader.loadTestsFromTestCase(First)])
        groups = unit_check.modules(suite)
        self.assertEqual([[t.id().split(".")[-1] for t in g] for g in groups], [["test_a", "test_b"], ["test_c"]])

    def test_a_long_module_goes_out_in_parts_keeping_each_fixture_whole(self):
        import types
        class Plain(unittest.TestCase):
            def test_a(self): pass
            def test_b(self): pass
            def test_c(self): pass
        class Shared(unittest.TestCase):
            @classmethod
            def setUpClass(cls): pass
            def test_d(self): pass
            def test_e(self): pass
        class Whole(unittest.TestCase):
            def test_f(self): pass
            def test_g(self): pass
        class Small(unittest.TestCase):
            def test_h(self): pass
        module = types.ModuleType("fixtured")
        module.setUpModule = lambda: None
        Plain.__module__ = Shared.__module__ = "long"
        Whole.__module__, Small.__module__ = "fixtured", "small"
        loader = unittest.TestLoader()
        durations = {"long": 400, "fixtured": 300, "small": 5}
        with patch.dict("sys.modules", {"fixtured": module}):
            suite = unittest.TestSuite([loader.loadTestsFromTestCase(c) for c in (Small, Whole, Plain, Shared)])
            got = unit_check.plan(suite, 4, durations)
            # 705 s over four workers is a share of 176 s: `long` goes out in three parts (Shared whole), `fixtured`
            # whole (a module fixture), `small` whole; the longest first
            self.assertEqual([(label, [t.id().split(".")[-1] for t in g]) for label, g in got],
                             [("fixtured", ["test_f", "test_g"]), ("long[1/3]", ["test_a", "test_b"]),
                              ("long[3/3]", ["test_d", "test_e"]), ("long[2/3]", ["test_c"]), ("small", ["test_h"])])
            # every test is in exactly one unit, as in the modules
            self.assertEqual(sorted(t.id() for _, g in got for t in g),
                             sorted(t.id() for g in unit_check.modules(suite) for t in g))
            # no module is split into parts shorter than MIN_PART, and without durations every module is whole
            self.assertEqual([label for label, _ in unit_check.plan(suite, 32, durations)],
                             ["fixtured", "long[4/4]", "long[1/4]", "long[2/4]", "long[3/4]", "small"])
            self.assertEqual(sorted(label for label, _ in unit_check.plan(suite, 4, {})), ["fixtured", "long", "small"])

    def test_durations_are_read_from_a_progress_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            progress, table = Path(tmp, "progress.txt"), Path(tmp, "durations.json")
            progress.write_text("   12.5 s     3 tests  ok  a.test_one\n    | detail\n  300.0 s    40 tests  FAIL  b.test_two\n",
                                encoding="utf-8", newline="")
            table.write_text('{"about": "kept", "seconds": {"old": 1}}\n', encoding="utf-8", newline="")
            with patch.object(unit_check, "DURATIONS", table), redirect_stdout(io.StringIO()), \
                    patch.object(unit_check, "ROOT", Path(tmp)):
                self.assertEqual(unit_check.main(["--durations-from", str(progress)]), 0)
            got = json.loads(table.read_text(encoding="utf-8"))
            self.assertEqual(got, {"about": "kept", "seconds": {"a.test_one": 12.5, "b.test_two": 300.0}})
            self.assertEqual(unit_check.load_durations(table), {"a.test_one": 12.5, "b.test_two": 300.0})

    def test_the_durations_table_names_modules_of_the_suite(self):
        table = unit_check.load_durations()
        self.assertGreater(len(table), 100)
        self.assertTrue(all(name.count(".") == 1 and name.split(".")[1].startswith("test_") for name in table))

    def test_units_and_modules_count_the_same_tests(self):
        def make():
            class Shared(unittest.TestCase):
                @classmethod
                def setUpClass(cls): cls.ready = True
                def test_one(self): self.assertTrue(self.ready)
                def test_two(self): self.assertTrue(self.ready)
            class Plain(unittest.TestCase):
                def test_three(self): pass
                def test_four(self): self.skipTest("skipped on purpose")
            loader = unittest.TestLoader()
            return unittest.TestSuite([loader.loadTestsFromTestCase(Shared), loader.loadTestsFromTestCase(Plain)])
        code, report = self.run_suite(make)
        self.assertEqual((code, report["tests"], report["skipped"]), (0, 4, 1))

    def test_a_worker_that_loads_fewer_tests_than_discovery_found_fails(self):
        # D-2272: a spawned worker loads a module by its name; eight test classes named another module, and none ran
        with tempfile.TemporaryDirectory() as tmp, patch.object(sys, "path", [tmp] + sys.path), patch.dict(sys.modules):
            Path(tmp, "unit_probe_d2272.py").write_text(
                "import unittest\nclass T(unittest.TestCase):\n    def test_one(self): pass\n", encoding="utf-8", newline="")
            for size, errors in ((None, 0), (1, 0), (2, 1)):
                with self.subTest(size=size):
                    got = unit_check.run("unit_probe_d2272", size)
                    self.assertEqual((got[0], got[2]), (1, errors))
                    self.assertEqual("loaded 1 tests, and discovery found 2" in got[4], bool(errors))

    def test_tests_that_name_no_test_module_fail_the_suite(self):
        def make(module):
            case = type("Case", (unittest.TestCase,), {"test_one": lambda self: None, "__module__": module})
            return unittest.TestSuite([case("test_one")])
        self.assertEqual(unit_check.strays([list(make("a.test_b")), list(make("a.helper"))]), ["a.helper"])
        self.assertEqual(self.run_suite(lambda: make("a.test_b"))[0], 0)
        self.assertEqual(self.run_suite(lambda: make("a.helper"))[0], 1)

    def test_empty_discovery_fails(self):
        code, report = self.run_suite(unittest.TestSuite)
        self.assertEqual((code, report["tests"]), (1, 0))

    def test_test_output_keeps_json_summary_parseable(self):
        code, report = self.run_suite(
            lambda: unittest.TestSuite([unittest.FunctionTestCase(lambda: print("test diagnostic"))]))
        self.assertEqual((code, report["tests"]), (0, 1))

    def test_failure_exits_nonzero(self):
        def fail():
            raise AssertionError("deliberate failure")
        code, report = self.run_suite(lambda: unittest.TestSuite([unittest.FunctionTestCase(fail)]))
        self.assertEqual((code, report["tests"], report["failures"]), (1, 1, 1))

    def test_discovery_import_error_exits_nonzero(self):
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "test_broken.py").write_text("raise ImportError('broken module')\n", encoding="utf-8", newline="")
            code, report = self.run_suite(lambda: unittest.TestLoader().discover(tmp))
        self.assertEqual((code, report["errors"]), (1, 1))
