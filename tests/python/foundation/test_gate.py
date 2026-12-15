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

    def test_no_step_that_needs_no_toolchain_names_the_compiled_one(self):
        # 1.1.0-rc.1: diagnostics, marked as needing no toolchain, ran `fortisc check --short` (X-1374) in shards
        # whose toolchain had not arrived, or that never get one (--py-shards), and failed there
        import re
        built = re.compile(r"""target["']\s*,\s*["'](?:release|debug)|target/(?:release|debug)""")
        self.assertFalse(gate.python_only("diagnostics"))
        for name, cmd, _ in gate.STEPS:
            tool = re.search(r"(?:conformance|docs/delivery|website|acceptance)/[\w/]*?\w+\.py", cmd)
            if name not in gate.PYTHON_ONLY or not tool or not (ROOT / tool.group(0)).exists():
                continue
            with self.subTest(step=name):
                self.assertIsNone(built.search((ROOT / tool.group(0)).read_text(encoding="utf-8")),
                                  f"{name} is in PYTHON_ONLY but {tool.group(0)} names compiler/target")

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


class GitHubShards(unittest.TestCase):
    """1.1.0-rc.2's release run on GitHub's runners: the shard plan by GitHub's timings, the checker's checks of its caches
    once, the frontend in parts, and the interpreter's run shared by the steps that read it."""

    def test_a_prerequisite_leaves_the_checks_of_the_caches_to_its_own_run(self):
        shards = gate.plan_shards("full", 16, 0, 660)
        runs = {}
        for shard in shards:
            for name, cmd, _, role in shard:
                runs.setdefault(name, []).append((cmd, role))
        for name, switch in gate.FULL_ENV.items():
            with self.subTest(step=name):
                self.assertEqual([role for _, role in runs[name]].count("own"), 1)
                for cmd, role in runs[name]:
                    self.assertEqual(cmd.startswith(switch + " "), role == "own", cmd)
        # the quick tier has no such checks, so its prerequisites are the steps' own commands
        quick = dict((n, c) for n, c, _ in gate.tier_steps("quick"))
        for shard in gate.plan_shards("quick", 8, 0, 660):
            for name, cmd, _, role in shard:
                if role == "prerequisite":
                    self.assertEqual(cmd, quick[name])

    def test_a_prerequisites_seconds_are_its_own_where_it_runs_without_the_checks(self):
        table = {"checker": 1105, gate.PREREQUISITE_KEY.format("checker"): 561, "execute": 1051, "native": 900}
        self.assertEqual(gate.step_seconds(table, "full", "checker"), 1105)
        self.assertEqual(gate.step_seconds(table, "full", "checker", "prerequisite"), 561)
        self.assertEqual(gate.step_seconds(table, "quick", "checker", "prerequisite"), 1105)    # no checks to leave out
        self.assertEqual(gate.step_seconds(table, "full", "execute", "prerequisite"), 1051)     # none timed: its own
        self.assertEqual(gate.step_seconds(table, "full", "native[2/4]"), 225)
        self.assertEqual(gate.step_seconds(table, "full", "native[2/3]"), 900 * gate.PART_SHARES["native"][1])
        self.assertEqual(gate.step_seconds(table, "full", "unknown"), gate.DEFAULT_SECONDS)

    def test_timings_keep_a_prerequisite_without_the_checks_apart(self):
        switch = gate.FULL_ENV["checker"]
        step = lambda name, seconds, cmd, role="own": {"step": name, "seconds": seconds, "role": role, "status": "pass", "command": cmd}  # noqa: E731
        reports = [{"tier": "full", "steps": [step("checker", 1100, f"{switch} python3 -I conformance/tools/checker_check.py")]},
                   # rc.2's prerequisites still made the checks: they count as the step's own run
                   {"tier": "full", "steps": [step("checker", 1300, f"{switch} python3 -I conformance/tools/checker_check.py", "prerequisite")]},
                   {"tier": "full", "steps": [step("checker", 560, "python3 -I conformance/tools/checker_check.py", "prerequisite"),
                                              step("execute", 900, "python3 -I conformance/tools/execute_check.py", "prerequisite")]},
                   {"tier": "quick", "steps": [step("checker", 500, "python3 -I conformance/tools/checker_check.py", "prerequisite")]}]
        with tempfile.TemporaryDirectory() as tmp:
            table, paths = Path(tmp, "timings.json"), []
            table.write_text("{}", encoding="utf-8", newline="")
            for i, r in enumerate(reports):
                paths.append(Path(tmp, f"{i}.json"))
                paths[-1].write_text(json.dumps(r), encoding="utf-8", newline="")
            with patch.object(gate, "TIMINGS", str(table)), redirect_stdout(io.StringIO()):
                gate.timings_from([str(x) for x in paths])
            got = json.loads(table.read_text(encoding="utf-8"))
        # execute's prerequisite without FORTIS_LIBRARY_VERIFY is timed apart too
        self.assertEqual(got, {"full": {"checker": 1200, "checker (prerequisite)": 560, "execute (prerequisite)": 900}, "quick": {"checker": 500}})

    def test_the_frontend_goes_in_parts_in_the_full_tier(self):
        commands = dict((n, c) for n, c, _ in gate.tier_steps("full"))
        self.assertTrue(gate.splittable("frontend", commands["frontend"]))
        self.assertNotIn("frontend", dict((n, c) for n, c, _ in gate.tier_steps("quick")))
        parts = sorted((name, cmd) for shard in gate.plan_shards("full", 16, 0, 660) for name, cmd, _, _ in shard if name.startswith("frontend"))
        k = len(parts)
        self.assertGreater(k, 1)
        self.assertLessEqual(k, gate.SPLIT_MAX["frontend"])
        for j, (name, cmd) in enumerate(parts, 1):
            self.assertEqual(name, f"frontend[{j}/{k}]")
            self.assertTrue(cmd.endswith(f"--binary compiler/target/debug/fortisc --shard {j}/{k}"), cmd)

    def test_the_frontend_parts_deal_every_case_once(self):
        import frontend_check
        self.assertEqual(frontend_check.shard([]), (1, 1))
        self.assertEqual(frontend_check.shard(["--binary", "x", "--shard", "2/3"]), (2, 3))
        for bad in (["--shard", "4/3"], ["--shard", "0/3"], ["--shard", "x"], ["--shard"]):
            with self.assertRaises(SystemExit):
                frontend_check.shard(bad)
        items = list(range(23))
        parts = [frontend_check.dealt(items, j, 4) for j in range(1, 5)]
        self.assertEqual(sorted(x for p in parts for x in p), items)
        self.assertEqual(parts[0], [0, 4, 8, 12, 16, 20])

    def test_a_step_that_reads_the_interpreter_joins_a_shard_that_runs_it(self):
        # rc.2's plan ran the interpreter (1,065 s on GitHub's runners) in a shard of its own for vm's 63 s
        table = {"syntax": 100, "execute": 1000, "native": 1800, "vm": 60, "fmt": 800, "lock": 450, "codec": 400, "batch": 550}
        with patch.object(gate, "load_timings", return_value=table):
            shards = gate.plan_shards("full", 5, 0, 600, list(table))
        runs = [s for s in shards if any(name == "execute" for name, _, _, _ in s)]
        self.assertEqual(len(runs), 3, shards)          # native's three parts, and vm beside one of them
        for shard in shards:
            with self.subTest(shard=shard):
                owns = [name for name, _, _, role in shard if role == "own"]
                self.assertTrue(owns)
            # no shard runs the interpreter for vm alone
            if any(name == "execute" for name, _, _, _ in shard):
                self.assertTrue(any(name.startswith("native[") for name, _, _, _ in shard), shard)

    def test_shard_seconds_wait_for_the_toolchain(self):
        table = {"syntax": 100, "checker": 1000, gate.PREREQUISITE_KEY.format("checker"): 500, "fmt": 800}
        waits = [("syntax", "", 0, "prerequisite"), ("fmt", "", 0, "own")]
        self.assertEqual(gate.shard_seconds("full", waits, table, 660), 660 + 800)
        self.assertEqual(gate.shard_seconds("full", waits, table, 660, 1.5), 660 + 1200)
        busy = [("syntax", "", 0, "prerequisite"), ("checker", "", 0, "prerequisite"), ("fmt", "", 0, "own")]
        self.assertEqual(gate.shard_seconds("full", busy, table, 400), 600 + 800)
        self.assertEqual(gate.shard_seconds("full", [("syntax", "", 0, "own")], table, 660), 100)     # never waits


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
