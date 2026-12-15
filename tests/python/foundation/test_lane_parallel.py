"""The checks that run their cases at once (validator, coverage, codec, batch, DI, OTLP, acceptance) give the same rows,
lines and reports, in the same order, as when they ran them one after another: every toolchain command is replaced
here by a fake that answers at once or after a short delay, the earlier cases last, so that they finish out of
order."""
import contextlib
import importlib.util
import io
import json
import os
import re
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import patch

from support import ROOT

import batch_check
import codec_check
import coverage_check
import di_check
import validator_check


def load(name, rel):
    spec = importlib.util.spec_from_file_location(name, ROOT / rel)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


otlp = load("otlp_check_parallel_test", "conformance/tools/otlp_check.py")
acceptance = load("acceptance_run_parallel_test", "acceptance/run.py")


def printed(fn, *args):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        code = fn(*args)
    return code, out.getvalue()


class Validator(unittest.TestCase):
    def fake(self, args, files=()):
        if args[:2] == ["validate", "--coverage"]:
            checks = [{"id": f"C1.r{i}", "subset": "g1", "covered": i != 2} for i in range(6)] + [{"id": "wf.x", "subset": "wf"}]
            return subprocess.CompletedProcess(args, 0, json.dumps({"checks": checks}), "")
        if args == ["validate"]:
            time.sleep(0.05)
            return subprocess.CompletedProcess(args, 0, "=== a\n=== b\nviolation x\n", "")
        if args[:2] == ["validate", "--runs"]:
            return subprocess.CompletedProcess(args, 0, "programs: 2, problems: 0\n", "")
        if args[0] == "vm":
            n = int(args[2][len("C1.r"):])
            time.sleep(0.01 * (6 - n))
            return subprocess.CompletedProcess(args, 0, f"observed: {'refused-ir:x' if n % 2 else 'ran'} {args[2]}\n", "")
        return subprocess.CompletedProcess(args, 0, "roundtrip: 2 programs\n" if "--roundtrip" in args else "", "")

    def test_the_commands_and_refusals_at_once_print_as_one_after_another(self):
        with patch.object(validator_check, "run", side_effect=self.fake):
            one = printed(validator_check.main, ["--jobs", "1"])
            many = printed(validator_check.main, ["--jobs", "8"])
        self.assertEqual(one, many)
        self.assertEqual(one[0], 1)
        self.assertEqual(re.findall(r"vm ran corrupted (\S+?):", one[1]), ["C1.r0", "C1.r2", "C1.r4"])


class Coverage(unittest.TestCase):
    def observe(self, path, binary, timeout=90):
        time.sleep(0.002 * (20 - int(path[1:])))
        return dict(command=[binary, path], exit=0, coverage=[{"kind": "coverage", "path": path}] if path != "p3" else [], stderr="")

    def contract(self, timeout=90):
        return dict(path="coverage CLI thresholds and lcov", ok=True, observations=[])

    def run_main(self, jobs, paths):
        with tempfile.TemporaryDirectory() as tmp, patch.object(coverage_check, "observe", side_effect=self.observe), \
                patch.object(coverage_check, "command_contract", side_effect=self.contract):
            out = Path(tmp) / "c.json"
            code, text = printed(coverage_check.main, paths + ["--json", str(out), "--jobs", str(jobs)])
            return code, text, out.read_text(encoding="utf-8")

    def test_rows_keep_the_programs_order(self):
        paths = [f"p{i}" for i in range(12)]
        one, many = self.run_main(1, paths), self.run_main(6, paths)
        self.assertEqual(one, many)
        self.assertEqual([r["path"] for r in json.loads(one[2])["rows"]], paths + ["coverage CLI thresholds and lcov"])
        self.assertIn("FAIL p3", one[1])

    def test_a_run_past_the_deadline_ends_the_rows_as_before(self):
        def timed(task, deadline):
            return None if task[0] == "p2" else (self.contract() if task[1] is None else self.observe(*task))
        with tempfile.TemporaryDirectory() as tmp, patch.object(coverage_check, "timed", side_effect=timed):
            out = Path(tmp) / "c.json"
            printed(coverage_check.main, ["p0", "p1", "p2", "p3", "--json", str(out), "--jobs", "3"])
            rows = json.loads(out.read_text(encoding="utf-8"))["rows"]
        self.assertEqual([r["path"] for r in rows], ["p0", "p1", "p2", "coverage CLI contract"])
        self.assertEqual(rows[2]["error"], "coverage comparison deadline passed")
        self.assertEqual(rows[3]["error"], "deadline passed")

    def test_timed_takes_its_share_of_what_is_left(self):
        with patch.object(coverage_check, "observe", side_effect=lambda p, b, t: t), \
                patch.object(coverage_check, "command_contract", side_effect=lambda t: t):
            self.assertIsNone(coverage_check.timed(("p", "bin/fortis"), time.monotonic() + 1))
            self.assertEqual(coverage_check.timed(("p", "bin/fortis"), time.monotonic() + 1000), 90)
            self.assertIsNone(coverage_check.timed(("contract", None), time.monotonic() + 3))
            self.assertAlmostEqual(coverage_check.timed(("contract", None), time.monotonic() + 100), 25, delta=1)


class Codec(unittest.TestCase):
    def task(self, item):
        kind, arg = item
        if kind == "check":
            time.sleep(0.05)
            return ["a.ft: checker E-TYP-001 line 1: x"]
        if kind == "round":
            root = tempfile.mkdtemp(prefix="codec-test-")
            return root, subprocess.CompletedProcess([], 0, "v1 true true\nv2 true false\n", "")
        if kind == "determinism":
            time.sleep(0.003 * (12 - arg))
            return (0 if arg != 4 else 1), ("same" if arg % 5 else "other")
        return f"order {arg % 3}"

    def run_main(self, jobs):
        # the report goes to a directory of the test's own, never to the checkout's conformance/codec/results.json
        with tempfile.TemporaryDirectory() as tmp, patch.object(codec_check, "task", side_effect=self.task), \
                patch.object(codec_check, "ROOT", tmp):
            os.makedirs(os.path.join(tmp, "conformance", "codec"))
            code, text = printed(codec_check.main, ["--runs", "12", "--jobs", str(jobs)])
            dumped = [Path(tmp, "conformance", "codec", "results.json").read_text(encoding="utf-8")]
        return code, text, dumped

    def test_the_runs_at_once_report_as_one_after_another(self):
        one, many = self.run_main(1), self.run_main(8)
        self.assertEqual(one, many)
        report = json.loads(one[2][0])
        self.assertEqual(report["determinism"]["digests"], {
            __import__("hashlib").sha256(b"other").hexdigest(): 3, __import__("hashlib").sha256(b"same").hexdigest(): 8})
        self.assertEqual(report["problems"][0], "a.ft: checker E-TYP-001 line 1: x")
        self.assertIn("determinism run 4: exit 1", report["problems"])


class Batch(unittest.TestCase):
    def fake_run(self, args, **kw):
        if len(args) > 20:              # the three runs over the corpus: answer late
            time.sleep(0.2)
            self.late.append(time.monotonic())
        else:
            self.early.append(time.monotonic())
        return subprocess.CompletedProcess(args, 1, "", "")

    def run_main(self, jobs):
        self.late, self.early = [], []
        with patch.object(batch_check, "run", side_effect=self.fake_run), \
                patch.object(batch_check, "tty", side_effect=lambda args, **env: ""):
            return printed(batch_check.main, ["--jobs", str(jobs)])

    def test_rows_print_in_order_while_the_corpus_runs_go_on(self):
        one = self.run_main(1)
        many = self.run_main(4)
        self.assertEqual(one, many)
        # with jobs, the other checks ran while the corpus runs were still going
        self.assertLess(min(self.early), max(self.late))
        self.assertTrue(one[1].splitlines()[0].startswith("FAIL check and the query database") or
                        one[1].splitlines()[0].startswith("PASS check and the query database"))


class Dependency(unittest.TestCase):
    def run_main(self, jobs, perms="2"):
        def fake(args, env=None, timeout=1800, cwd=ROOT):
            time.sleep(0.001 * (len(" ".join(map(str, args))) % 7))
            return 0, "", ""
        with patch.object(di_check, "run", side_effect=fake):
            return printed(di_check.main, ["--permutations", perms, "--jobs", str(jobs)])

    def test_rows_print_in_order(self):
        self.assertEqual(self.run_main(1), self.run_main(8))

    def test_the_permutations_are_drawn_in_the_order_of_one_loop(self):
        import random
        got = []
        files = sorted(os.path.join(di_check.CORPUS, f) for f in os.listdir(di_check.CORPUS) if f.endswith(".ft"))
        noalloc = [os.path.join(di_check.SPIKE, "noalloc", f + ".ft") for f in ("wiring", "wiring_provenance")]
        subjects = [di_check.relative(p) for p in files if di_check.header(p)[0] == "execute"] + [di_check.relative(p) for p in noalloc]
        packages = sorted(os.listdir(os.path.join(di_check.CORPUS, "packages")))
        rnd = random.Random(1009)
        want = [(rel, di_check.permute(open(os.path.join(ROOT, rel), encoding="utf-8").read(), rnd)) for rel in subjects for _ in range(3)]
        want += [(pkg, di_check.permute(open(os.path.join(di_check.CORPUS, "packages", pkg, "src", "app.ft"), encoding="utf-8").read(), rnd))
                 for pkg in packages for _ in range(3)]
        lock = threading.Lock()

        def record(name, text):
            with lock:
                got.append((name, text))
            return "", "", True, 0
        with patch.object(di_check, "run", side_effect=lambda *a, **k: (0, "", "")), \
                patch.object(di_check, "permuted", side_effect=record), patch.object(di_check, "permuted_package", side_effect=record):
            printed(di_check.main, ["--permutations", "3", "--seed", "1009", "--jobs", "1"])
        self.assertEqual(got, want)


class Otlp(unittest.TestCase):
    def run_main(self, jobs):
        seen = []
        lock = threading.Lock()

        def judge(backend, mode, command, receiver, root, log):
            time.sleep(0.002 * (len(otlp.MODES) - otlp.MODES.index(mode)))
            source = next((Path(c) for c in command if c.endswith("otlp.ft")), None)
            port_named = source is not None and str(receiver.server.server_port) in source.read_text(encoding="utf-8")
            with lock:
                seen.append((backend, mode, id(receiver), port_named or mode in ("names", "weave", "mail") or backend == "native"))
            return {"errors": [] if mode != "slow" else ["late"], "normalized": [{"mode": "same"}], "mean_us": 10.0 if mode != "on" else 12.0, "median_us": 1}
        with tempfile.TemporaryDirectory() as tmp, patch.object(otlp, "ROOT", Path(tmp)), patch.object(otlp, "judge", side_effect=judge), \
                patch.object(otlp, "run_command", return_value=(0, "")), patch.object(otlp, "CORPUS", ROOT / "tests/cases/telemetry/otlp.ft"), \
                patch("sys.argv", ["otlp_check.py", "--jobs", str(jobs)]):
            code, text = printed(otlp.main)
            report = json.loads((Path(tmp) / "build/otlp/report.json").read_text(encoding="utf-8"))
        report.pop("elapsed_seconds")
        return code, text, report, seen

    def test_modes_at_once_report_as_one_after_another(self):
        one, many = self.run_main(1), self.run_main(8)
        self.assertEqual(one[:3], many[:3])
        self.assertTrue(all(ok for *_, ok in many[3]))
        receivers = {}
        for backend, mode, receiver, _ in many[3]:
            receivers.setdefault(backend, set()).add(receiver)
        # every interpreter and VM mode had a collector of its own; the native modes shared one
        self.assertEqual(len(receivers["interpreter"]), len(otlp.MODES))
        self.assertEqual(len(receivers["vm"]), len(otlp.MODES))
        self.assertEqual(len(receivers["native"]), 1)
        self.assertEqual([m for b, m, _, _ in many[3] if b == "native"], list(otlp.MODES))


class Acceptance(unittest.TestCase):
    def run_checked(self, jobs):
        def fake(argv, **kw):
            time.sleep(0.001 * (hash(" ".join(map(str, argv))) % 9))
            return subprocess.CompletedProcess(argv, 0, "", "")
        with tempfile.TemporaryDirectory() as tmp, patch.object(acceptance.tempfile, "tempdir", tmp), \
                patch.object(acceptance.subprocess, "run", side_effect=fake):
            harness = acceptance.Harness("a")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                harness.checked(jobs)
            # the temporary directories' own names are random (the run's, tempfile's `tmpXXXXXXXX`, and the harness's
            # own inside it); the rest of the log is kept
            tidy = lambda value: re.sub(r"\btmp[a-z0-9_]{8}\b", "tmpRANDOM", re.sub(r"(acceptance-a-(?:[a-z]+-)*)[a-z0-9_]{8}\b", r"\1RANDOM", json.dumps(acceptance.relative(value), sort_keys=True)))  # noqa: E731
            steps = [{k: v for k, v in s.items() if k not in ("started", "duration_ms")} for s in harness.steps]
            checks = [dict(c, detail={k: v for k, v in c["detail"].items() if k != "seconds"} if isinstance(c["detail"], dict) else c["detail"]) for c in harness.checks]
            return tidy(steps), tidy(checks), harness.outputs, re.sub(r"'seconds': [0-9.]+", "'seconds': S", out.getvalue())

    def test_the_log_keeps_its_order(self):
        one, many = self.run_checked(1), self.run_checked(8)
        self.assertEqual(one, many)
        labels = [s["step"] for s in json.loads(one[0])]
        self.assertEqual(labels[:3], ["check", "run", "native build"])
        self.assertEqual(labels[-1], "mutant 4 run")
        self.assertTrue(any(c["check"] == "one negative per diagnostic class with a producer" for c in json.loads(one[1])))


if __name__ == "__main__":
    unittest.main()
