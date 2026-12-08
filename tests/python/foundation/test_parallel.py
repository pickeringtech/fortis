"""conformance/tools/parallel.py: a check's cases at once, every result in the order of its input, and the gate's
budget of cores (gate.py `run_phases`, `run_step`)."""
import os
import threading
import time
import unittest
from unittest.mock import patch

import gate
import parallel


def square(x):
    # a little later for the earlier items, so that they finish last
    time.sleep(0.02 * (5 - x % 5))
    return x * x


def fail_at_three(x):
    if x == 3:
        raise ValueError("case 3")
    return x


def worker_pid(_):
    time.sleep(0.05)
    return os.getpid()


class Jobs(unittest.TestCase):
    def test_option_then_environment_then_default_then_cores(self):
        self.assertEqual(parallel.jobs(["--jobs", "3"], environ={"FORTIS_JOBS": "7"}), 3)
        self.assertEqual(parallel.jobs(["--jobs=5"], environ={}), 5)
        self.assertEqual(parallel.jobs(["-j", "2", "--json"], environ={}), 2)
        self.assertEqual(parallel.jobs(["--json"], environ={"FORTIS_JOBS": "7"}), 7)
        self.assertEqual(parallel.jobs([], default=4, environ={}), 4)
        self.assertEqual(parallel.jobs([], environ={}), parallel.cores())
        self.assertEqual(parallel.jobs(["--jobs", "auto"], environ={"FORTIS_JOBS": "7"}), parallel.cores())
        self.assertEqual(parallel.jobs(["--jobs", "0"], environ={}), 1)
        self.assertEqual(parallel.jobs([], environ={"FORTIS_JOBS": "x"}, default=2), 2)

    def test_start_method(self):
        self.assertEqual(parallel.start_method("linux", {}), "fork")
        self.assertEqual(parallel.start_method("darwin", {}), "spawn")
        self.assertEqual(parallel.start_method("win32", {}), "spawn")
        self.assertEqual(parallel.start_method(None, {"FORTIS_START": "spawn"}), "spawn")


class Ordered(unittest.TestCase):
    def test_results_keep_the_order_of_the_input(self):
        items = list(range(12))
        want = [x * x for x in items]
        for processes in (False, True):
            for jobs in (1, 4, 50):
                with self.subTest(processes=processes, jobs=jobs):
                    self.assertEqual(parallel.run_all(square, items, jobs, processes), want)

    def test_spawned_workers_run_a_module_function(self):
        with patch.dict(os.environ, {"FORTIS_START": "spawn"}):
            self.assertEqual(parallel.run_all(square, range(6), 3, processes=True), [x * x for x in range(6)])

    def test_forked_workers_run_a_closure(self):
        if parallel.start_method() != "fork":
            self.skipTest("fork is Linux's")
        offset = 100
        self.assertEqual(parallel.run_all(lambda x: x + offset, range(5), 3, processes=True), [100, 101, 102, 103, 104])

    def test_an_exception_comes_at_its_case(self):
        for processes in (False, True):
            got = []
            with self.subTest(processes=processes), self.assertRaises(ValueError):
                for r in parallel.ordered(fail_at_three, range(8), 4, processes):
                    got.append(r)
            self.assertEqual(got, [0, 1, 2])

    def test_one_job_runs_in_this_process(self):
        self.assertEqual(set(parallel.run_all(worker_pid, range(3), 1, processes=True)), {os.getpid()})
        self.assertNotIn(os.getpid(), parallel.run_all(worker_pid, range(4), 2, processes=True))

    def test_threads_run_at_once_up_to_jobs(self):
        live, peak, lock = [0], [0], threading.Lock()

        def one(_):
            with lock:
                live[0] += 1
                peak[0] = max(peak[0], live[0])
            time.sleep(0.05)
            with lock:
                live[0] -= 1
        parallel.run_all(one, range(12), 3)
        self.assertEqual(peak[0], 3)


class Budget(unittest.TestCase):
    """The gate runs steps together within its budget of cores and tells each its share (FORTIS_JOBS)."""

    def run_phases(self, names, cores, jobs=0, timings=None, widths=None):
        live, peak, starts, lock = {}, [0], [], threading.Lock()

        def one(st, n):
            with lock:
                live[st[0]] = n
                peak[0] = max(peak[0], sum(live.values()))
                starts.append((st[0], n, dict(live)))
            time.sleep(0.03)
            with lock:
                del live[st[0]]
            return {"step": st[0], "status": "pass", "seconds": 0, "tail": [], "cores": n}
        planned = [(nm, "true", 1) for nm in names]
        with patch.dict(gate.WIDTH, widths or {}, clear=widths is not None):
            done = list(gate.run_phases(planned, one, jobs, cores, timings))
        return done, peak[0], starts

    def test_never_more_cores_than_the_budget_and_every_step_runs(self):
        names = ["names", "checker", "execute", "frontend", "fmt", "lock", "tests", "codec"]
        widths = {"execute": 8, "frontend": 16, "fmt": 6}
        for cores in (1, 4, 10, 32):
            with self.subTest(cores=cores):
                done, peak, starts = self.run_phases(names, cores, widths=widths)
                self.assertEqual(sorted(r["step"] for r in done), sorted(names))
                self.assertLessEqual(peak, cores)
                for name, n, _ in starts:
                    self.assertGreaterEqual(n, 1)
                    self.assertLessEqual(n, min(widths.get(name, 1), cores))
                    if widths.get(name, 1) == 1:
                        self.assertEqual(n, 1)          # a step that runs its children one by one claims one core

    def test_steps_that_build_natively_run_together_and_the_build_check_after_them(self):
        # fortisc locks each program's crate (D-2265); build_check.py deletes the shared runtimes, so nothing that
        # builds natively may run beside it
        native = ["otlp", "packages", "di", "tests", "docset", "showcase", "migration", "lock", "acceptance-a", "native", "parity"]
        _, _, starts = self.run_phases(["build", "features"] + native, 32)
        self.assertGreater(max(len(set(live) & set(native)) for _, _, live in starts), 1)
        for name, _, live in starts:
            self.assertFalse("build" in live and set(live) & set(native), (name, live))
        self.assertEqual({n for n, _, _ in gate.STEPS if gate.PHASE_OF.get(n, gate.INDEPENDENT) == gate.PHASE_OF["build"]},
                         {"build", "features", "genparser"})

    def test_the_clean_clones_run_while_a_shard_waits_for_the_toolchain(self):
        # build[1/2] needs no toolchain and touches nothing in this checkout; build[2/2] deletes the shared runtimes
        planned = [("build[1/2]", "x", 1), ("build[2/2]", "x", 1), ("otlp", "x", 1), ("native[1/3]", "x", 1)]
        later = gate.priorities({"build": 1000, "otlp": 200, "native": 900}, planned, toolchain_later=True)
        _, _, starts = self.run_phases([n for n, _, _ in planned], 2, timings=later)
        self.assertEqual([n for n, _, _ in starts], ["build[1/2]", "otlp", "native[1/3]", "build[2/2]"])

    def test_the_longest_starts_first(self):
        _, _, starts = self.run_phases(["names", "checker", "execute"], 1, timings={"names": 5, "checker": 50, "execute": 20})
        self.assertEqual([n for n, _, _ in starts], ["checker", "execute", "names"])

    def test_steps_at_once_are_limited_by_jobs(self):
        _, _, starts = self.run_phases(["names", "checker", "execute", "fmt"], 32, jobs=2)
        self.assertTrue(all(len(live) <= 2 for _, _, live in starts))

    def test_a_step_alone_has_the_whole_budget(self):
        _, _, starts = self.run_phases(["cargo-build-release", "querydb", "view"], 12, widths={"view": 4, "cargo-build-release": 32})
        self.assertEqual([(n, c) for n, c, _ in starts], [("cargo-build-release", 12), ("querydb", 1), ("view", 4)])
        self.assertTrue(all(len(live) == 1 for _, _, live in starts))

    def test_the_share_reaches_the_step_as_fortis_jobs(self):
        env = gate.step_env("/tmp/x", host="linux", environ={"PATH": "/bin"}, cores=6)
        self.assertEqual(env["FORTIS_JOBS"], "6")
        self.assertNotIn("FORTIS_JOBS", gate.step_env("/tmp/x", host="linux", environ={"PATH": "/bin"}))

    def test_timings_are_averages_over_every_shard_that_ran_the_step(self):
        # CI's runners differ by a factor of two, so one shard's own run of a step is no measure of it
        import contextlib
        import io
        import json
        import tempfile
        step = lambda name, seconds, role="own", status="pass": {"step": name, "seconds": seconds, "role": role, "status": status}  # noqa: E731
        reports = [{"tier": "full", "steps": [step("execute", 400), step("parity[1/2]", 100), step("lock", 9, status="fail (exit 1)")]},
                   {"tier": "full", "steps": [step("execute", 900, "prerequisite"), step("parity[2/2]", 150)]},
                   {"tier": "quick", "steps": [step("execute", 333)]}]
        with tempfile.TemporaryDirectory() as tmp:
            table, paths = os.path.join(tmp, "timings.json"), []
            with open(table, "w", encoding="utf-8", newline="") as out:
                json.dump({"about": "x", "full": {"lock": 5}}, out)
            for i, r in enumerate(reports):
                paths.append(os.path.join(tmp, f"{i}.json"))
                with open(paths[-1], "w", encoding="utf-8", newline="") as out:
                    json.dump(r, out)
            with patch.object(gate, "TIMINGS", table), contextlib.redirect_stdout(io.StringIO()):
                gate.timings_from(paths)
            with open(table, encoding="utf-8") as f:
                self.assertEqual(json.load(f), {"about": "x", "full": {"execute": 650, "lock": 5, "parity": 250}, "quick": {"execute": 333}})

    def test_a_steps_parts_share_its_seconds(self):
        self.assertEqual([gate.part_share(p) for p in ("native", "native[2/4]", "build[1/2]", "build[2/2]")], [1, 0.25, 0.7, 0.3])
        for name, shares in gate.PART_SHARES.items():
            self.assertAlmostEqual(sum(shares), 1, msg=name)

    def test_a_delivered_toolchain_is_named_to_the_steps(self):
        self.assertNotIn("FORTIS_DELIVERED_TOOLCHAIN", gate.step_env("/tmp/x", host="linux", environ={"PATH": "/bin"}))
        with patch.object(gate, "DELIVERED", True):
            self.assertEqual(gate.step_env("/tmp/x", host="linux", environ={"PATH": "/bin"})["FORTIS_DELIVERED_TOOLCHAIN"], "1")

    def test_a_shard_runs_its_steps_within_its_runners_cores(self):
        import contextlib
        import io
        import json
        import tempfile
        live, peak, seen, lock = {}, [0], [], threading.Lock()

        def run(tree, name, cmd, minutes, cores=None):
            with lock:
                live[name] = cores
                peak[0] = max(peak[0], len(live))
                seen.append((name, cores))
            time.sleep(0.02)
            with lock:
                del live[name]
            return {"step": name, "command": cmd, "status": "pass", "seconds": 0, "tail": [], "cores": cores}
        with tempfile.TemporaryDirectory() as tmp, patch.object(gate, "run_step", side_effect=run), \
                contextlib.redirect_stdout(io.StringIO()):
            out = os.path.join(tmp, "shard.json")
            self.assertEqual(gate.main(["--tree", tmp, "--tier", "quick", "--shard", "1/1", "--cores", "4", "--json", out]), 0)
            report = json.load(open(out, encoding="utf-8"))
        self.assertEqual(report["jobs"], 0)                         # auto: the budget, not one step at a time
        self.assertGreater(peak[0], 1)
        self.assertTrue(all(1 <= c <= 4 for _, c in seen))
        # the report keeps the steps in the shard's order, whatever order they ran in
        self.assertEqual([s["step"] for s in report["steps"]], [n for n, _, _, _ in gate.plan_shards("quick", 1)[0]])

    def test_a_part_of_a_split_step_keeps_the_steps_phase_and_width(self):
        # parity reads the checker's and the interpreter's results
        _, _, starts = self.run_phases(["parity[1/2]", "checker", "execute", "migration[1/8]", "migration[2/8]", "names"], 32,
                                       widths={"parity": 3, "migration": 16, "checker": 16, "execute": 16})
        order = [n for n, _, _ in starts]
        self.assertGreater(order.index("parity[1/2]"), max(order.index("checker"), order.index("execute")))
        self.assertEqual(dict((n, c) for n, c, _ in starts)["parity[1/2]"], 3)

    def test_with_a_toolchain_to_come_the_steps_needing_none_start_first(self):
        planned = [("syntax", "x", 1), ("native", "x", 1), ("checker", "x", 1), ("docset[1/2]", "x", 1)]
        timings = {"syntax": 10, "native": 900, "checker": 100, "docset": 400}
        self.assertEqual(gate.priorities(timings, planned), {"syntax": 10, "native": 900, "checker": 100, "docset[1/2]": 400})
        later = gate.priorities(timings, planned, toolchain_later=True)
        self.assertGreater(min(later["syntax"], later["checker"]), max(later["native"], later["docset[1/2]"]))
        _, _, starts = self.run_phases([n for n, _, _ in planned], 1, timings=later)
        self.assertEqual([n for n, _, _ in starts][:2], ["syntax", "checker"])

    def test_every_width_is_a_step_of_the_gate(self):
        steps = {name for name, _, _ in gate.STEPS}
        self.assertLessEqual(set(gate.WIDTH), steps)
        self.assertLessEqual(set(gate.PHASE_OF), steps)


if __name__ == "__main__":
    unittest.main()
