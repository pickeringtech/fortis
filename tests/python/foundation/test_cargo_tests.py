"""conformance/tools/cargo_tests.py, the gate's cargo-test step: cargo's build messages read, every binary started as
cargo starts it (its recording runner), run at once within the budget of cores, and every result reported. Nothing
here builds: cargo is replaced by a stand-in that starts the runner as cargo does."""
from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

import cargo_tests as ct

# the step's former command (gate.py STEPS, cargo-test, until 3 Dec 2026): the tool runs exactly these
FORMER = ("cd compiler && cargo test --release && cargo test --release -p fortis-query-db --test alloc -- --test-threads=1"
          " && cargo test --release -p fortis-runtime --features http --test server --test client --test smtp"
          " && cargo test --release -p fortis-native --features data --test data_adapters"
          " && cargo test --release -p fortis-native --features http,data --lib")


def artifact(name, kind, exe, test=True, package="fortis-x"):
    return json.dumps({"reason": "compiler-artifact", "package_id": f"path+file:///r/compiler/crates/{package}#{package}@1.0.0",
                       "manifest_path": f"/r/compiler/crates/{package}/Cargo.toml",
                       "target": {"kind": [kind], "crate_types": ["bin"], "name": name, "src_path": f"/r/{name}.rs", "test": True},
                       "profile": {"opt_level": "3", "test": test}, "features": [], "filenames": [exe], "executable": exe, "fresh": True})


class Invocations(unittest.TestCase):
    def test_the_runs_are_the_former_command_in_order(self):
        runs = []
        for part in FORMER.split(" && ")[1:]:
            words = shlex.split(part)
            self.assertEqual(words[:2], ["cargo", "test"])
            args, _, rest = " ".join(words[2:]).partition(" -- ")
            runs.append((tuple(args.split()), tuple(rest.split())))
        self.assertEqual(tuple(runs), ct.INVOCATIONS)

    def test_the_parts_divide_the_workspaces_packages(self):
        import re
        (first, _), = ct.invocations(part=1)
        second = ct.invocations(part=2)
        self.assertEqual(first, ("--release", "-p", "fortisc", "-p", "fortis-lower"))
        self.assertEqual(second[0][0], ("--release", "--workspace", "--exclude", "fortisc", "--exclude", "fortis-lower", "--features", ct.FEATURES))
        self.assertEqual(second[1:], ct.INVOCATIONS[1:])
        self.assertTrue(ct.runs_doctests(first) and ct.runs_doctests(second[0][0]))
        for part in (1, 2):
            self.assertFalse(any("--release" in args for args, _ in ct.invocations(True, part)))
        # `-p X` and `--exclude X` divide the packages in two only where X is one of them
        manifest = open(os.path.join(ct.COMPILER, "Cargo.toml"), encoding="utf-8").read()
        members = re.search(r"^members = \[.*\]$", manifest, re.M).group(0)
        for package in ct.FIRST_PART:
            self.assertIn(f'"crates/{package}"', members)
        with redirect_stdout(io.StringIO()):
            self.assertEqual(ct.main(["--part", "3/2"]), 2)

    def test_each_part_builds_its_packages_with_the_whole_runs_features(self):
        # without fortisc, fortis-runtime and fortis-vm lost their HTTP and data features, and 205 tests with them
        for part in (1, 2):
            self.assertEqual(ct.feature_problems(ct.invocations(part=part)[0][0]), [])
        bare = tuple(a for a in ct.invocations(part=2)[0][0] if a not in ("--features", ct.FEATURES))
        lost = ct.feature_problems(bare)
        # the whole run's features of fortis-runtime: data, http, postgres (X-1407) and tokens, and `testing` since X-1417's
        # local issuer
        self.assertTrue(any(p.startswith("fortis-runtime ") and "data,http,postgres,testing,tokens" in p for p in lost), lost)
        self.assertTrue(any(p.startswith("fortis-vm ") for p in lost), lost)
        with patch.object(ct, "feature_problems", return_value=["x is built without y"]), redirect_stdout(io.StringIO()) as out:
            self.assertEqual(ct.main(["--part", "2/2"]), 1)
        self.assertIn("x is built without y", out.getvalue())

    def test_the_debug_build_runs_the_same_invocations_without_release(self):
        self.assertIs(ct.invocations(), ct.INVOCATIONS)
        debug = ct.invocations(debug=True)
        self.assertEqual(len(debug), len(ct.INVOCATIONS))
        for (args, tests), (release_args, release_tests) in zip(debug, ct.INVOCATIONS):
            self.assertNotIn("--release", args)
            self.assertEqual(list(args), [a for a in release_args if a != "--release"])
            self.assertEqual(tests, release_tests)              # the allocator test keeps its one thread

    def test_only_the_run_that_names_no_target_runs_doctests(self):
        self.assertEqual([ct.runs_doctests(args) for args, _ in ct.INVOCATIONS], [True, False, False, False, False])
        self.assertTrue(ct.runs_doctests(("--release", "--doc")))
        self.assertTrue(ct.target_selected(("--test=alloc",)))

    def test_the_allocator_test_keeps_one_thread(self):
        alloc = [t for a, t in ct.INVOCATIONS if "alloc" in a]
        self.assertEqual(alloc, [("--test-threads=1",)])
        self.assertEqual(ct.claim({"argv": ["x", "--test-threads=1"], "cores": 40}, 32), 1)
        self.assertEqual(ct.claim({"argv": ["x"], "cores": 40}, 32), 32)
        self.assertEqual(ct.claim({"argv": ["x"]}, 32), 1)
        self.assertEqual(ct.thread_flag(["x", "--test-threads", "3"]), 3)
        self.assertIsNone(ct.thread_flag(["x", "--nocapture"]))


class Messages(unittest.TestCase):
    def test_test_executables_are_read_once_in_order(self):
        lines = ["   Compiling x", artifact("lib", "lib", "/t/deps/x-1"), artifact("x", "bin", "/t/release/x", test=False),
                 artifact("editions", "test", "/t/deps/editions-2"), "{not json", artifact("lib", "lib", "/t/deps/x-1"),
                 json.dumps({"reason": "build-finished", "success": True}),
                 json.dumps({"reason": "compiler-artifact", "profile": {"test": True}, "executable": None, "target": {"kind": ["lib"]}})]
        got = ct.artifacts(lines)
        self.assertEqual([(k, n, e) for _, k, n, e in got], [("lib", "lib", "/t/deps/x-1"), ("test", "editions", "/t/deps/editions-2")])
        self.assertEqual(ct.package_name(got[0][0]), "fortis-x")
        self.assertEqual(ct.package_name("fortis-y 1.0.0 (path+file:///r/fortis-y)"), "fortis-y")
        self.assertEqual(ct.package_name("path+file:///r/compiler/query-db#fortis-query-db@1.0.0"), "fortis-query-db")

    def test_results_lines(self):
        text = ("running 3 tests\ntest a ... ok\n\ntest result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 1.2s\n")
        self.assertEqual(ct.results(text), [("ok", 2, 0, 1, 0, 0)])
        failed = "test result: FAILED. 4 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s"
        self.assertEqual(ct.results(failed), [("FAILED", 4, 1, 0, 0, 0)])
        doc = ("   Doc-tests fortis_syntax\n\nrunning 2 tests\n\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.3s\n"
               "   Doc-tests fortis_vm\n\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.0s\n")
        self.assertEqual(ct.doc_results(doc), [("fortis_syntax", ("ok", 2, 0, 0, 0, 0)), ("fortis_vm", ("ok", 0, 0, 0, 0, 0))])

    def test_a_binary_passes_only_with_one_passing_result_and_exit_zero(self):
        ok = "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s"
        task = {"kind": "test"}
        self.assertTrue(ct.describe(task, (0, ok, 1.0, 4))[0])
        self.assertFalse(ct.describe(task, (101, ok, 1.0, 4))[0])
        self.assertFalse(ct.describe(task, (0, "no result line", 1.0, 4))[0])
        self.assertFalse(ct.describe(task, (0, ok + "\n" + ok, 1.0, 4))[0])
        self.assertFalse(ct.describe(task, (0, ok.replace("ok.", "FAILED.").replace("0 failed", "1 failed"), 1.0, 4))[0])
        self.assertFalse(ct.describe(task, ("timeout after 3600 s", ok, 1.0, 4))[0])


class Runner(unittest.TestCase):
    def test_the_runner_variable_and_its_words(self):
        self.assertEqual(ct.runner_variable("x86_64-unknown-linux-gnu"), "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER")
        self.assertEqual(ct.runner_variable("x86_64-pc-windows-msvc"), "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER")
        self.assertIsNone(ct.runner_command("/opt/my python/python3", "/r/cargo_tests.py"))
        self.assertEqual(ct.runner_command("/usr/bin/python3", "/r/cargo_tests.py"), "/usr/bin/python3 -I -S /r/cargo_tests.py --runner")

    def test_the_runner_records_how_cargo_starts_a_binary_and_runs_nothing(self):
        with tempfile.TemporaryDirectory() as tmp:
            record = os.path.join(tmp, "starts.jsonl")
            built = os.path.join(tmp, "built.txt")
            open(record, "w", encoding="utf-8", newline="").close()
            Path(built).write_text("/t/deps/a-1\n/t/deps/b-2\n", encoding="utf-8", newline="")
            env = dict(os.environ, CARGO_TESTS_CAPTURE=record, CARGO_TESTS_BUILT=built, CARGO_MANIFEST_DIR=tmp, CARGO_TARGET_X_RUNNER="r")
            for exe in ("/t/deps/a-1", "/t/deps/b-2"):
                r = subprocess.run(shlex.split(ct.runner_command()) + [exe, "--test-threads=1"], cwd=tmp, env=env,
                                   capture_output=True, text=True, encoding="utf-8", timeout=60)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertEqual(ct.results(r.stdout), [("ok", 0, 0, 0, 0, 0)])
            starts = ct.captured(open(record, encoding="utf-8").read().splitlines(), drop=("CARGO_TARGET_X_RUNNER",))
        self.assertEqual([s["argv"] for s in starts], [["/t/deps/a-1", "--test-threads=1"], ["/t/deps/b-2", "--test-threads=1"]])
        self.assertEqual({os.path.realpath(s["cwd"]) for s in starts}, {os.path.realpath(tmp)})
        self.assertEqual(starts[0]["env"]["CARGO_MANIFEST_DIR"], tmp)
        self.assertNotIn("CARGO_TARGET_X_RUNNER", starts[0]["env"])
        self.assertNotIn("CARGO_TESTS_CAPTURE", starts[0]["env"])
        self.assertNotIn("CARGO_TESTS_BUILT", starts[0]["env"])

    def test_the_runner_runs_a_program_the_build_did_not_list(self):
        # rustdoc starts each doctest through cargo's runner: it must run, as it would with none
        with tempfile.TemporaryDirectory() as tmp:
            record, built, doctest = (os.path.join(tmp, n) for n in ("starts.jsonl", "built.txt", "rust_out"))
            open(record, "w", encoding="utf-8", newline="").close()
            Path(built).write_text("/t/deps/a-1\n", encoding="utf-8", newline="")
            Path(doctest).write_text(f"#!{sys.executable} -I\nimport sys\nprint('the doctest ran', sys.argv[1:])\nsys.exit(3)\n", encoding="utf-8", newline="")
            os.chmod(doctest, 0o755)
            env = dict(os.environ, CARGO_TESTS_CAPTURE=record, CARGO_TESTS_BUILT=built)
            r = subprocess.run(shlex.split(ct.runner_command()) + [doctest, "--x"], cwd=tmp, env=env, capture_output=True, text=True, encoding="utf-8", timeout=60)
            self.assertEqual((r.returncode, r.stdout.strip()), (3, "the doctest ran ['--x']"))
            self.assertEqual(open(record, encoding="utf-8").read(), "")
    def test_cargo_must_start_exactly_the_binaries_the_build_listed(self):
        built = [("p", "test", "a", "/t/a"), ("p", "lib", "p", "/t/p")]
        self.assertEqual(ct.same_binaries([{"argv": ["/t/p"]}, {"argv": ["/t/a"]}], built), [])
        self.assertTrue(ct.same_binaries([{"argv": ["/t/p"]}], built))
        self.assertTrue(ct.same_binaries([{"argv": ["/t/p"]}, {"argv": ["/t/a"]}, {"argv": ["/t/c"]}], built))


class Running(unittest.TestCase):
    def test_a_binary_runs_in_its_directory_with_its_environment_and_threads(self):
        script = "import os; print(os.getcwd()); print(os.environ.get('RUST_TEST_THREADS')); print(os.environ.get('MARK'))"
        with tempfile.TemporaryDirectory() as tmp:
            task = {"argv": [sys.executable, "-I", "-c", script], "cwd": tmp, "env": dict(os.environ, MARK="here")}
            code, text, _ = ct.run_one(task, 6)
            self.assertEqual(code, 0)
            self.assertEqual(text.split(), [os.path.realpath(tmp), "6", "here"])
            task["argv"] = [sys.executable, "-I", "-c", script, "--test-threads=1"]
            code, text, _ = ct.run_one(task, 6)
            self.assertEqual(text.split()[1], "None")

    def test_a_binary_past_its_deadline_is_stopped_and_fails(self):
        with patch.object(ct, "BINARY_SECONDS", 1):
            t = time.monotonic()
            code, _, _ = ct.run_one({"argv": [sys.executable, "-I", "-c", "import time; time.sleep(30)"], "cwd": ".", "env": dict(os.environ)}, 1)
        self.assertLess(time.monotonic() - t, 20)
        self.assertEqual(code, "timeout after 1 s")

    def test_quiet_binaries_run_last_and_alone_and_a_finished_run_is_kept(self):
        tasks = [{"name": f"t{i}", "argv": ["x"], "cores": 1, "seconds": 0, "group": None} for i in range(8)]
        tasks[2]["quiet"] = tasks[5]["quiet"] = True
        tasks[6]["done"] = (0, "already ran", 9.0, 1)
        live, order, lock = set(), [], threading.Lock()

        def run(task, n):
            with lock:
                order.append((task["name"], set(live)))
                live.add(task["name"])
            time.sleep(0.02)
            with lock:
                live.discard(task["name"])
            return 0, "", 0.02
        done = ct.schedule(tasks, 4, run)
        self.assertEqual(sorted(done), list(range(8)))
        self.assertEqual(done[6], (0, "already ran", 9.0, 1))
        self.assertEqual([name for name, _ in order[-2:]], ["t2", "t5"])
        self.assertEqual([others for _, others in order[-2:]], [set(), set()])
        self.assertNotIn("t6", [name for name, _ in order])

    def test_the_budget_holds_groups_run_alone_and_the_longest_start_first(self):
        tasks = [{"name": f"t{i}", "argv": ["x"], "cores": i % 7 + 1, "seconds": 0, "group": None} for i in range(30)]
        tasks[3].update(seconds=500, cores=40)
        tasks[4]["argv"] = ["x", "--test-threads=1"]
        for i in (10, 11, 12):
            tasks[i]["group"] = 0
        live, peak, order, lock = {}, [0], [], threading.Lock()

        def run(task, n):
            with lock:
                order.append(task["name"])
                live[task["name"]] = n
                peak[0] = max(peak[0], sum(live.values()))
                self.assertLessEqual(sum(1 for k in live if k in ("t10", "t11", "t12")), 1)
            time.sleep(0.02)
            with lock:
                del live[task["name"]]
            return 0, "", 0.02
        for budget in (1, 5, 16):
            order.clear()
            with self.subTest(budget=budget):
                done = ct.schedule(tasks, budget, run)
                self.assertEqual(sorted(done), list(range(30)))
                self.assertLessEqual(peak[0], budget)
                self.assertEqual(order[0], "t3")
                self.assertEqual(done[3][3], min(40, budget))
                self.assertEqual(done[4][3], 1)
            peak[0] = 0


class Step(unittest.TestCase):
    """The whole tool against a stand-in for cargo (a small program run in its place): it lists its test binaries
    (small Python programs here) when it builds, and when it runs, it starts each through the runner as cargo does,
    and then, for a run that names no target, the doctests through the runner as rustdoc does."""

    FAKE = r'''
import json, os, shlex, subprocess, sys
args = sys.argv[1:]
exes = [e for e in os.environ["FAKE_EXES"].split(os.pathsep) if e]
if "--no-run" in args:
    if os.environ.get("FAKE_FAIL_BUILD") and os.environ["FAKE_FAIL_BUILD"] in " ".join(args):
        sys.stderr.write("error[E0425]: cannot find value `x`\nerror: could not compile\n")
        sys.exit(101)
    for e in ([] if os.environ.get("FAKE_NO_LIST") else exes):
        print(json.dumps({"reason": "compiler-artifact", "package_id": "path+file:///r/crates/fortis-x#fortis-x@1.0.0",
                          "target": {"kind": ["test"], "name": os.path.basename(e)}, "profile": {"test": True}, "executable": e}))
    sys.exit(0)
runner = shlex.split(next(v for k, v in os.environ.items() if k.startswith("CARGO_TARGET_") and k.endswith("_RUNNER")))
test_args = args[args.index("--") + 1:] if "--" in args else []
for e in exes:
    sys.stdout.flush()
    if subprocess.run(runner + [e] + test_args, cwd=os.environ["FAKE_PKG"]).returncode:
        sys.exit(101)
flags = ("--lib", "--test", "--tests", "--bins", "--doc")
if not any(a in flags for a in args):
    print("   Doc-tests x", flush=True)
    sys.exit(0 if subprocess.run(runner + [os.environ["FAKE_DOCTEST"]], cwd=os.environ["FAKE_PKG"]).returncode == 0 else 101)
'''

    def run_main(self, outcomes, argv=("--jobs", "4"), seen=None, **env):
        ok = "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.0s"
        with tempfile.TemporaryDirectory() as tmp:
            exes = []
            for name, (code, line) in outcomes.items():
                exe = os.path.join(tmp, name)
                Path(exe).write_text(f"#!{sys.executable} -I\nimport os, sys\nprint('running in', os.getcwd())\nprint({ok if line is None else line!r})\n"
                                     f"print('threads', os.environ.get('RUST_TEST_THREADS'))\nsys.exit({code})\n", encoding="utf-8", newline="")
                os.chmod(exe, 0o755)
                exes.append(exe)
            pkg = os.path.join(tmp, "pkg")
            os.makedirs(pkg)
            doctest = os.path.join(tmp, "rust_out")
            Path(doctest).write_text(f"#!{sys.executable} -I\nprint('test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; "
                                     f"0 filtered out; finished in 0.0s')\n", encoding="utf-8", newline="")
            os.chmod(doctest, 0o755)
            fake = os.path.join(tmp, "fake_cargo.py")
            Path(fake).write_text(self.FAKE, encoding="utf-8", newline="")
            out = io.StringIO()
            def command(args):
                if seen is not None:
                    seen.append(list(args))
                return [sys.executable, "-I", fake] + list(args)
            with patch.object(ct, "cargo_command", command), \
                    patch.object(ct, "host_triple", return_value="x86_64-unknown-linux-gnu"), \
                    patch.dict(os.environ, dict(FAKE_EXES=os.pathsep.join(exes), FAKE_PKG=pkg, FAKE_DOCTEST=doctest, **env)), \
                    redirect_stdout(out):
                code = ct.main(list(argv))
            return code, out.getvalue(), pkg

    def test_every_binary_of_every_run_runs_and_passes(self):
        code, out, pkg = self.run_main({"a-1": (0, None), "b-2": (0, None)})
        self.assertEqual(code, 0, out)
        # five runs of two stand-in binaries each, and the doctests of the first run
        self.assertEqual(out.count("ok  "), 11, out)
        self.assertIn("doctests of 1 libraries", out)
        self.assertIn("cargo tests: OK", out)
        self.assertIn("32 passed, 0 failed, 10 ignored", out)

    def test_the_debug_option_builds_and_runs_every_invocation_in_the_debug_build(self):
        seen = []
        code, out, _ = self.run_main({"a-1": (0, None)}, argv=("--jobs", "4", "--debug"), seen=seen)
        self.assertEqual(code, 0, out)
        self.assertGreaterEqual(len(seen), 2 * len(ct.INVOCATIONS))       # a build and a run of each
        self.assertFalse(any("--release" in args for args in seen), seen)
        release = []
        self.run_main({"a-1": (0, None)}, seen=release)
        self.assertTrue(all("--release" in args for args in release), release)

    def test_a_failing_binary_fails_the_step_with_its_output(self):
        bad = "test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.0s"
        code, out, pkg = self.run_main({"a-1": (0, None), "b-2": (101, bad)})
        self.assertEqual(code, 1)
        self.assertIn("FAIL", out)
        self.assertIn("cargo tests: FAILED", out)
        self.assertIn(f"running in {os.path.realpath(pkg)}", out)       # the failing binary's own output follows

    def test_the_allocator_run_keeps_its_thread_argument(self):
        code, out, _ = self.run_main({"a-1": (0, None)}, argv=("--jobs", "8", "--json", os.devnull))
        self.assertEqual(code, 0, out)
        lines = [l for l in out.splitlines() if "fortis-query-db --test alloc" in l]
        self.assertTrue(lines and all(" 1 cores  1 threads" in l for l in lines), out)
        others = [l for l in out.splitlines() if l.startswith("ok  ") and "alloc" not in l and "doctests" not in l]
        self.assertTrue(others and all(" 8 threads" in l for l in others), out)        # the step's share, --jobs 8

    def test_a_build_that_fails_fails_the_step_before_anything_runs(self):
        code, out, _ = self.run_main({"a-1": (0, None)}, FAKE_FAIL_BUILD="--test alloc")
        self.assertEqual(code, 1)
        self.assertNotIn("ok  ", out)
        self.assertIn("--test alloc --no-run` did not build (exit 101)", out)
        self.assertIn("error[E0425]", out)

    def test_binaries_cargo_would_start_beyond_the_build_fail_the_step(self):
        code, out, _ = self.run_main({"a-1": (0, None)}, FAKE_NO_LIST="1")
        self.assertEqual(code, 1)
        self.assertIn("cargo would run 1 binaries, the build listed 0", out)


if __name__ == "__main__":
    unittest.main()
