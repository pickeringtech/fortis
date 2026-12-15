"""The steps that run their independent parts at once (conformance/tools/parallel.py) give each part's result in its
place: parity_check's VM, native and application A runs, and build_check's two clean clones."""
import os
import threading
import time
import unittest
from unittest import mock

import build_check
import parity_check


class Overlap:
    """Records how many calls run at once."""

    def __init__(self):
        self.live, self.peak, self.lock = 0, 0, threading.Lock()

    def __call__(self, value):
        with self.lock:
            self.live += 1
            self.peak = max(self.peak, self.live)
        time.sleep(0.05)
        with self.lock:
            self.live -= 1
        return value


class Parity(unittest.TestCase):
    def test_the_vm_native_and_application_runs_go_at_once_each_to_its_place(self):
        overlap = Overlap()
        with mock.patch.object(parity_check, "run_split", side_effect=lambda cmd, paths, timeout: overlap(cmd)), \
                mock.patch.object(parity_check, "parse_vm", side_effect=lambda out: {"vm": out}), \
                mock.patch.object(parity_check, "parse_native", side_effect=lambda out: {"native": out}), \
                mock.patch.object(parity_check, "application_a", side_effect=lambda excluded, core: overlap({"app": core})):
            got = parity_check.runs(["a.ft"], True, set(), True, 3)
            self.assertEqual(got, ({"vm": "vm"}, {"native": "native"}, {"app": True}))
            self.assertEqual(overlap.peak, 3)
            self.assertEqual(parity_check.runs(["a.ft"], False, set(), False, 3), ({"vm": "vm"}, {"native": "native"}, None))
            one = Overlap()
            with mock.patch.object(parity_check, "application_a", side_effect=lambda excluded, core: one({"app": core})):
                parity_check.runs(["a.ft"], True, set(), False, 1)
            self.assertEqual(one.peak, 1)


class Clones(unittest.TestCase):
    def test_both_clones_build_at_once_and_split_the_steps_share(self):
        overlap = Overlap()
        calls = []

        def clone(c, in_git, commit, jobs):
            calls.append((os.path.basename(c), jobs))
            return overlap((os.path.basename(c), 0, "", ""))
        with mock.patch.object(build_check, "clean_clone", side_effect=clone):
            with mock.patch.dict(os.environ, {"FORTIS_JOBS": "24"}):
                got = build_check.clean_clones(["/w/clone-a", "/w/the-second-clone"])
            self.assertEqual([g[0] for g in got], ["clone-a", "the-second-clone"])
            self.assertEqual(overlap.peak, 2)
            self.assertEqual(sorted(calls), [("clone-a", 12), ("the-second-clone", 12)])
            calls.clear()
            env = {k: v for k, v in os.environ.items() if k != "FORTIS_JOBS"}
            with mock.patch.dict(os.environ, env, clear=True):
                build_check.clean_clones(["/w/clone-a", "/w/the-second-clone"])
            self.assertEqual(sorted(calls), [("clone-a", None), ("the-second-clone", None)])   # Cargo's own default by hand


class TargetChecks(unittest.TestCase):
    """matrix_check takes features' `check --target` checks of the same gate run instead of running them again."""

    def setUp(self):
        import tempfile
        import features_check
        import matrix_check
        self.features, self.matrix = features_check, matrix_check
        self.tmp = tempfile.mkdtemp(prefix="fortis-targets-test-")
        self.result = os.path.join(self.tmp, "features-targets.json")
        self.patches = [mock.patch.object(features_check, "TARGETS_RESULT", self.result),
                        mock.patch.object(matrix_check, "TARGETS_RESULT", self.result)]
        for p in self.patches:
            p.start()

    def tearDown(self):
        import shutil
        for p in self.patches:
            p.stop()
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_a_gate_run_reads_its_own_result_and_refuses_any_other(self):
        rows = [{"check": "three", "ok": True, "detail": ""}, {"check": "four", "ok": True, "detail": ""}]
        run = {"FORTIS_GATE_RUN": "gate-one", "FORTIS_GATE_STEPS": "execute,features,matrix"}
        # missing: a failure, never a pass
        ok, why = self.matrix.target_checks(run)
        self.assertFalse(ok)
        self.assertIn("missing", why)
        with mock.patch.dict(os.environ, run):
            self.features.write_targets(rows)
        self.assertEqual(self.matrix.target_checks(run), (True, "features check: OK"))
        # another gate run's result, or another commit's
        ok, why = self.matrix.target_checks({"FORTIS_GATE_RUN": "gate-two", "FORTIS_GATE_STEPS": "features,matrix"})
        self.assertFalse(ok)
        self.assertIn("gate run", why)
        with mock.patch.object(self.features, "head", return_value="0" * 40), mock.patch.dict(os.environ, run):
            self.features.write_targets(rows)
        ok, why = self.matrix.target_checks(run)
        self.assertFalse(ok)
        self.assertIn("commit", why)
        # a failing check fails the scenarios, with the line a `--targets` run ends with
        with mock.patch.dict(os.environ, run):
            self.features.write_targets([rows[0], dict(rows[1], ok=False)])
        self.assertEqual(self.matrix.target_checks(run), (False, "features check: FAILED"))
        self.assertEqual([f for f in os.listdir(self.tmp) if f.endswith(".part")], [])

    def test_by_hand_or_without_the_features_step_the_checks_run_in_matrix(self):
        import subprocess
        done = subprocess.CompletedProcess([], 0, "PASS a\n\n2 checks, 2 pass\nfeatures check: OK\n", "")
        for environ in ({}, {"FORTIS_GATE_RUN": "gate-one", "FORTIS_GATE_STEPS": "execute,matrix"}):
            with self.subTest(environ=environ), mock.patch.object(self.matrix.subprocess, "run", return_value=done) as run:
                self.assertEqual(self.matrix.target_checks(environ), (True, "features check: OK"))
                self.assertIn("--targets", run.call_args.args[0])

    def test_the_gate_runs_matrix_after_features_and_names_its_run(self):
        import gate
        self.assertLess(gate.PHASE_OF["features"], gate.PHASE_OF["matrix"])
        self.assertNotIn(gate.PHASE_OF["matrix"], gate.ALONE)
        with mock.patch.object(gate, "RUN_TMP", "/x/build/tmp/gate-abc"), mock.patch.object(gate, "PLANNED", ["features", "matrix"]):
            env = gate.step_env("/t", host="linux", environ={})
            self.assertEqual((env["FORTIS_GATE_RUN"], env["FORTIS_GATE_STEPS"]), ("gate-abc", "features,matrix"))
        self.assertNotIn("FORTIS_GATE_RUN", gate.step_env("/t", host="linux", environ={}))


class FrontendBuilds(unittest.TestCase):
    """features_check takes the frontend step's comparison of the checker's builds in the same gate run (D-2268)."""

    def setUp(self):
        import tempfile
        import features_check
        import gate_results
        self.features, self.results = features_check, gate_results
        tmp = tempfile.TemporaryDirectory(prefix="fortis-builds-test-")
        self.addCleanup(tmp.cleanup)
        patched = mock.patch.object(gate_results, "FOLDER", tmp.name)
        patched.start()
        self.addCleanup(patched.stop)

    def test_a_gate_run_reads_its_own_result_and_refuses_any_other(self):
        run = {"FORTIS_GATE_RUN": "gate-one", "FORTIS_GATE_STEPS": "frontend,features"}
        good = {"binary": self.features.DEBUG_FORTISC, "line": "builds: 5 fixtures, 0 differ between the release and the other build"}
        self.assertIn("missing", self.features.builds_line(run))
        self.results.write("frontend-builds", good, run)
        self.assertEqual(self.features.builds_line(run), good["line"])
        self.assertIn("gate run", self.features.builds_line(dict(run, FORTIS_GATE_RUN="gate-two")))
        self.results.write("frontend-builds", dict(good, binary="elsewhere/fortisc"), run)
        self.assertIn("not the debug build", self.features.builds_line(run))
        with mock.patch.object(self.results, "head", return_value="0" * 40):
            self.results.write("frontend-builds", good, run)
        self.assertIn("commit", self.features.builds_line(run))

    def test_by_hand_or_without_the_frontend_step_the_comparison_runs_in_features(self):
        self.assertIsNone(self.features.builds_line({}))
        self.assertIsNone(self.features.builds_line({"FORTIS_GATE_RUN": "gate-one", "FORTIS_GATE_STEPS": "features"}))

    def test_the_gate_runs_features_after_frontend(self):
        import gate
        self.assertLess(gate.PHASE_OF.get("frontend", gate.INDEPENDENT), gate.PHASE_OF["features"])

    def test_one_differing_record_is_counted_whatever_the_count(self):
        import frontend_check
        same = {f"p{i}": [{"code": "E-TYP-010", "line": i}] for i in range(12)}
        self.assertIn(", 0 differ", frontend_check.compare_builds(same, {k: list(v) for k, v in same.items()})[0])
        for n in (1, 10):           # `10 differ` once passed as `0 differ`
            other = dict(same, **{f"p{i}": [] for i in range(n)})
            line, differing = frontend_check.compare_builds(same, other)
            self.assertEqual(len(differing), n)
            self.assertNotIn(", 0 differ", line)
        self.assertEqual(frontend_check.compare_builds(same, {})[1], sorted(same))


class ShardPlan(unittest.TestCase):
    """The full tier's shards: every step has one owner, and no shard runs a step again only to own it, unless its own run
    checks the caches (gate.verifies), which its runs as a prerequisite leave to it."""

    def test_a_step_is_owned_where_a_shard_already_runs_it(self):
        import gate
        for n, py, build in ((6, 1, 0), (12, 0, 400), (14, 1, 0), (16, 0, 660)):
            shards = gate.plan_shards("full", n, py, build)
            owners = [nm for s in shards for nm, _, _, role in s if role == "own"]
            self.assertEqual(len(owners), len(set(owners)))
            for step in ("execute", "checker"):
                runs = [role for s in shards for nm, _, _, role in s if nm == step]
                self.assertEqual(runs.count("own"), 1)
            # names' own run is its run as the plan's prerequisite: one run, in the plan's shard
            self.assertEqual([nm for s in shards for nm, _, _, _ in s].count("names"), 1)
            # the plan judges this commit's results, so its shard makes them
            plan = next(s for s in shards if any(nm == "plan" and role == "own" for nm, _, _, role in s))
            self.assertLessEqual({"names", "packages", "checker", "execute"}, {nm for nm, _, _, _ in plan})

    def test_the_parts_of_build_are_its_clones_and_its_other_checks(self):
        import gate
        self.assertTrue(gate.python_only("build[1/2]"))         # the clones build the compilers they use
        self.assertFalse(gate.python_only("build[2/2]"))
        self.assertFalse(gate.python_only("build"))
        commands = {nm: cmd for nm, cmd, _ in gate.tier_steps("full")}
        self.assertTrue(gate.splittable("build", commands["build"]))
        self.assertFalse(gate.splittable("build", dict((nm, cmd) for nm, cmd, _ in gate.tier_steps("quick"))["build"]))
        self.assertEqual(build_check.main(["--shard", "3/2"]) if build_check.NET else 2, 2)


class CacheChecks(unittest.TestCase):
    def test_the_full_tier_checks_each_cache_in_one_step(self):
        import gate
        full = dict((n, c) for n, c, _ in gate.tier_steps("full"))
        quick = dict((n, c) for n, c, _ in gate.tier_steps("quick"))
        for name, switch in gate.FULL_ENV.items():
            self.assertTrue(full[name].startswith(switch + " "), full[name])
            self.assertNotIn(switch, quick.get(name, ""))
        # every check switch the toolchains have, but the runtime store's, whose own Rust test builds afresh and compares
        self.assertEqual(sorted(s.split("=")[0] for switches in gate.FULL_ENV.values() for s in switches.split()),
                         ["FORTIS_CHECK_REUSE_VERIFY", "FORTIS_DIGEST_CACHE", "FORTIS_EFFECT_SHARE_VERIFY", "FORTIS_LIBRARY_CACHE",
                          "FORTIS_LIBRARY_LOAD_VERIFY", "FORTIS_LIBRARY_VERIFY", "FORTIS_PARSE_CACHE_VERIFY"])


class ViewWatch(unittest.TestCase):
    def test_the_viewer_alone_runs_between_the_snapshots(self):
        # the reference parser marks the parse-cache entries it reads, so its answers are not the viewer's writes (D-2267)
        import contextlib
        import io
        import types
        import parallel
        import view_check
        events = []

        def viewer(argv, **_):
            events.append("view")
            return types.SimpleNamespace(stdout='{"name": "errors"}\n' if "--queries" in argv else "", returncode=0)

        def reference(fn, cases, jobs, **_):
            events.append("reference")
            return [None for _ in cases]
        with mock.patch.object(view_check, "snapshot", side_effect=lambda: events.append("snapshot") or ({}, [])), \
                mock.patch.object(view_check.subprocess, "run", side_effect=viewer), \
                mock.patch.object(view_check, "tty_run", side_effect=lambda args: events.append("view") or ""), \
                mock.patch.object(view_check, "files", return_value=["a.ft"]), \
                mock.patch.object(view_check, "grammar"), \
                mock.patch.object(parallel, "run_all", side_effect=reference), contextlib.redirect_stdout(io.StringIO()):
            view_check.main([])
        first, last = events.index("snapshot"), len(events) - 1 - events[::-1].index("snapshot")
        self.assertEqual(events.count("snapshot"), 2)
        self.assertEqual(set(events[first + 1:last]), {"view"})
        self.assertNotIn("view", events[:first] + events[last + 1:])
        self.assertIn("reference", events[last + 1:])


class Parts(unittest.TestCase):
    """vm_check and ir_check split one fortisc run into consecutive parts run at once, joined in order."""

    def test_consecutive_parts_in_order(self):
        import vm_check
        items = list(range(10))
        for jobs in (1, 3, 4, 10, 50):
            parts = vm_check.in_parts(items, jobs)
            self.assertEqual([x for p in parts for x in p], items)
            self.assertLessEqual(len(parts), jobs)
        self.assertEqual(vm_check.in_parts([], 4), [])

    def test_a_split_run_joins_its_parts_in_order_and_native_is_never_split(self):
        import vm_check
        seen = []

        def fake(cmd, paths, env=None, timeout=7200):
            seen.append((cmd, list(paths)))
            time.sleep(0.01 * (5 - len(seen)))
            return "".join(f"=== {p}\nobserved: {cmd}\n" for p in paths)
        paths = [f"p{i}.ft" for i in range(7)]
        with mock.patch.object(vm_check, "run_split", side_effect=fake):
            joined = vm_check.run_parts("vm", paths, 3)
            self.assertEqual(joined, "".join(f"=== {p}\nobserved: vm\n" for p in paths))
            self.assertEqual(len(seen), 3)
            seen.clear()
            vm_check.run_parts("native", paths, 3)
            self.assertEqual(seen, [("native", paths)])


class NativeHold(unittest.TestCase):
    def test_the_commands_that_build_natively_take_their_lock(self):
        import sys
        import chains
        fortis = [sys.executable, "-I", "/r/bin/fortis"]
        self.assertEqual(chains.native_kind(["/r/compiler/target/release/fortisc", "native", "a.ft", "--tests"]), "prod")
        self.assertEqual(chains.native_kind(["/r/compiler/target/release/fortisc", "build", "a.ft"]), "build")
        self.assertEqual(chains.native_kind(fortis + ["build", "app", "--out", "x"]), "build")
        for argv in (fortis + ["run", "app"], ["/r/fortisc", "vm", "a.ft"], ["/r/fortisc", "check", "build"], fortis + ["test", "native"]):
            self.assertIsNone(chains.native_kind(argv), argv)
        with mock.patch.object(chains, "native_lock") as lock:
            with chains.holding(fortis + ["run", "app"]):
                pass
            lock.assert_not_called()
            chains.holding(fortis + ["build", "app"])
            lock.assert_called_once_with("build")


class ReviewParts(unittest.TestCase):
    """review_check runs its four parts at once and writes their output in order, stopping where a part failed."""

    def run_main(self, outcomes):
        import contextlib
        import io
        import sys
        from support import ROOT
        sys.path.insert(0, str(ROOT / "conformance" / "lock"))
        import review_check
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.object(review_check, "part", side_effect=lambda name: outcomes[name]), \
                mock.patch.dict(os.environ, {"FORTIS_JOBS": "1"}), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = review_check.main()
        return code, out.getvalue(), err.getvalue()

    def test_every_part_in_order_and_a_failure_stops_the_run_at_its_place(self):
        ok = {"review": ("r\n", 0, None), "round2": ("2\n", 0, None), "round3": ("3\n", 0, None), "walk": ("w\n", 0, None)}
        self.assertEqual(self.run_main(ok), (0, "r\n2\n3\nw\n", ""))
        self.assertEqual(self.run_main(dict(ok, round2=("2\n", 1, None))), (1, "r\n2\n", ""))
        self.assertEqual(self.run_main(dict(ok, review=("r\n", None, "Traceback\nAssertionError: x\n"))),
                         (1, "r\n", "Traceback\nAssertionError: x\n"))
        # the walk's own status is not the run's, as before
        self.assertEqual(self.run_main(dict(ok, walk=("w\n", 1, None)))[0], 0)


if __name__ == "__main__":
    unittest.main()
