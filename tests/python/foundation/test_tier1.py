"""Tier-1 evidence must distinguish a missing prerequisite from a passing build."""
import io
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import textwrap
import unittest
import unittest.mock
from contextlib import redirect_stdout
from unittest.mock import patch

from support import ROOT  # first: it puts the gate's tools on the path
import gate
import tier1
import tier1_release
import unit_check
import vendor_tree


class Portability(unittest.TestCase):
    def test_skips_only_host_specific_probes(self):
        for name, _, _ in gate.STEPS:
            self.assertIsNone(gate.platform_skip(name, "linux"))
        for host in ("darwin", "win32"):
            for name in ("build", "features", "matrix", "lock", "querydb"):
                self.assertTrue(gate.platform_skip(name, host))
            for name in ("unit", "cargo-test", "checker", "execute", "vm", "native", "parity"):
                self.assertIsNone(gate.platform_skip(name, host))
        self.assertIsNone(gate.platform_skip("soundness", "darwin"))
        self.assertTrue(gate.platform_skip("soundness", "win32"))

    def test_windows_steps_run_in_git_bash_with_this_interpreter(self):
        steps = "python3 -I conformance/tools/run.py --json && cd compiler && python3 -I b.py"
        for host in ("linux", "darwin"):
            self.assertEqual(gate.step_shell(host, {"FORTIS_BASH": "/elsewhere/bash"}), "bash")
            self.assertEqual(gate.step_command(steps, host, "/other/python"), steps)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            bash = Path(directory, "Git", "bin", "bash.exe")
            bash.parent.mkdir(parents=True)
            bash.write_text("", encoding="utf-8", newline="")
            self.assertEqual(gate.step_shell("win32", {"ProgramFiles": directory}), str(bash))
            self.assertEqual(gate.step_shell("win32", {"ProgramFiles": directory, "FORTIS_BASH": "D:/git/bash.exe"}),
                             "D:/git/bash.exe")
            self.assertEqual(gate.step_shell("win32", {"ProgramFiles": str(Path(directory, "absent"))}), "bash")
        python = "C:\\hosted tool\\Python\\3.12\\x64\\python.exe"
        self.assertEqual(gate.step_command(steps, "win32", python),
                         "'C:/hosted tool/Python/3.12/x64/python.exe' -I conformance/tools/run.py --json && cd compiler && "
                         "'C:/hosted tool/Python/3.12/x64/python.exe' -I b.py")
        for unchanged in ("cd compiler && cargo build --release", "bin/python3 -I x.py", "mypython3 -I x.py", "python3.12 x.py"):
            self.assertEqual(gate.step_command(unchanged, "win32", python), unchanged)

    def test_a_step_runs_through_the_host_shell_and_command(self):
        run = unittest.mock.Mock(return_value=subprocess.CompletedProcess([], 0, "", ""))
        with patch.object(gate, "step_shell", return_value="SHELL"), \
                patch.object(gate, "step_command", side_effect=lambda cmd: "ADAPTED " + cmd), \
                patch.object(gate.subprocess, "run", run), patch.object(gate, "run_tree", run):
            row = gate.run_step(str(ROOT), "syntax", "python3 -I x.py", 1)
        self.assertEqual(run.call_args.args[0], ["SHELL", "-c", "ADAPTED python3 -I x.py"])
        self.assertEqual((row["status"], row["command"]), ("pass", "python3 -I x.py"))

    def test_windows_steps_name_this_interpreter_for_the_rust_tests(self):
        # D-1770: fortis_testkit::process::python takes PYTHON first; elsewhere the tests find python3 as before
        base = {"PATH": "/bin", "PYTHON": "/user/python"}
        for host in ("linux", "darwin"):
            env = gate.step_env("/step/tmp", host, base, "/gate/python")
            self.assertEqual(env, dict(base, TMPDIR="/step/tmp", TMP="/step/tmp", TEMP="/step/tmp"))
        env = gate.step_env("C:/step/tmp", "win32", base, "C:\\Python312\\python.exe")
        self.assertEqual((env["PYTHON"], env["TEMP"], env["PATH"]), ("C:\\Python312\\python.exe", "C:/step/tmp", "/bin"))
        self.assertEqual(gate.step_env("t", "win32", {})["PYTHON"], gate.sys.executable)
        run = unittest.mock.Mock(return_value=subprocess.CompletedProcess([], 0, "", ""))
        with patch.object(gate, "step_env", return_value={"MARK": "1"}) as step_env, \
                patch.object(gate.subprocess, "run", run), patch.object(gate, "run_tree", run):
            gate.run_step(str(ROOT), "syntax", "python3 -I x.py", 1)
        self.assertEqual(run.call_args.kwargs["env"], {"MARK": "1"})
        self.assertTrue(step_env.call_args.args[0])
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            for host, want in (("linux", None), ("win32", tier1.sys.executable)):
                with patch.object(tier1.subprocess, "run", return_value=subprocess.CompletedProcess([], 0)) as run, \
                        patch.dict("os.environ", {}, clear=False):
                    os.environ.pop("PYTHON", None)
                    tier1.command(["cargo", "test"], Path(directory) / "cargo.log", 1, host=host)
                self.assertEqual(run.call_args.kwargs["env"].get("PYTHON"), want)

    def test_skip_is_in_the_step_report_without_launching(self):
        with patch.object(gate.sys, "platform", "darwin"), patch.object(gate.subprocess, "run") as run:
            row = gate.run_step(str(ROOT), "build", "must not execute", 1)
        run.assert_not_called()
        self.assertEqual(row["status"], "skipped")
        self.assertIn("unshare", row["tail"][0])

    def test_missing_target_is_unavailable_but_source_errors_fail(self):
        for text, want in (("error[E0463]: can't find crate for `std`", "unavailable"),
                           ("error[E0308]: mismatched types", "fail")):
            row = tier1.classify_cross({"status": "fail", "tail": [text]})
            self.assertEqual(row["status"], want)

    def test_command_records_success_failure_timeout_and_missing_tool(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            for effect, want in ((subprocess.CompletedProcess([], 0), "pass"),
                                 (subprocess.CompletedProcess([], 3), "fail"),
                                 (subprocess.TimeoutExpired([], 1), "timeout"),
                                 (FileNotFoundError("tool missing"), "unavailable")):
                options = {"side_effect": effect} if isinstance(effect, Exception) else {"return_value": effect}
                with patch.object(tier1.subprocess, "run", **options) as run:
                    row = tier1.command(["tool"], Path(directory) / "command.log", 1)
                self.assertEqual(row["status"], want)
                self.assertEqual(run.call_args.kwargs["timeout"], 1)
                self.assertEqual(run.call_args.kwargs["env"]["CARGO_NET_OFFLINE"], "true")

    def test_unavailable_probe_exits_two_and_writes_evidence(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            with patch.object(tier1, "ROOT", Path(directory)), patch.object(tier1, "probe", return_value=[{"status": "unavailable"}]), redirect_stdout(io.StringIO()):
                self.assertEqual(tier1.main(["--mode", "probe"]), 2)
            report = json.loads((Path(directory) / "build/tier1/report.json").read_text(encoding="utf-8"))
            self.assertEqual(report["verdict"], "UNAVAILABLE")

    def test_a_windows_step_stops_its_whole_tree_at_its_deadline(self):
        # D-2181: killing only the shell left its command holding the pipes, and the gate waited for it
        calls = []

        class Step:
            pid, returncode, reads = 4242, None, 0

            def communicate(self, timeout=None):
                self.reads += 1
                if self.reads == 1:
                    raise subprocess.TimeoutExpired("step", timeout)
                return "out line\n", "err line\n"

            def kill(self):
                calls.append("kill")

        with patch.object(gate.sys, "platform", "win32"), patch.object(gate, "step_shell", return_value="bash"), \
                patch.object(gate, "platform_skip", return_value=None), \
                patch.object(gate.subprocess, "Popen", return_value=Step()) as popen, \
                patch.object(gate.subprocess, "run", side_effect=lambda argv, **kw: calls.append(argv)):
            row = gate.run_step(str(ROOT), "syntax", "python3 -I x.py", 1)
        self.assertIn("creationflags", popen.call_args.kwargs)  # its own process group
        self.assertEqual(calls, [["taskkill", "/T", "/F", "/PID", "4242"], "kill"])
        self.assertEqual((row["status"], row["tail"]), ("timeout after 1 min", ["out line", "err line"]))
        # elsewhere a step runs as before, and a timeout's partial output may be bytes or text
        self.assertEqual(gate.as_text(b"a\xff"), "a\ufffd")
        self.assertEqual((gate.as_text("b"), gate.as_text(None)), ("b", ""))

    def test_hosts_without_a_safe_fork_spawn_their_workers(self):
        # D-2181: Windows cannot fork, and macOS cannot fork safely once system libraries are loaded; Linux forks
        self.assertEqual(unit_check.start_method("linux"), "fork")
        for host in ("win32", "darwin"):
            self.assertEqual(unit_check.start_method(host), "spawn")

    def test_spawned_workers_run_real_modules_by_name_and_report_progress(self):
        # a spawned worker loads its module by name, on the import path the parent's discovery left (D-2181)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            folder = Path(directory)
            (folder / "spawned_pass.py").write_text("import unittest\nclass P(unittest.TestCase):\n"
                                                    "    def test_one(self): pass\n    def test_two(self): pass\n", encoding="utf-8", newline="")
            (folder / "spawned_fail.py").write_text("import unittest\nclass F(unittest.TestCase):\n"
                                                    "    def test_bad(self): self.fail('deliberate')\n", encoding="utf-8", newline="")
            sys.path.insert(0, str(folder))
            try:
                suite = unittest.TestSuite([unittest.defaultTestLoader.loadTestsFromName(n) for n in ("spawned_pass", "spawned_fail")])
                output, progress = io.StringIO(), folder / "progress.txt"
                with patch.object(unit_check, "start_method", return_value="spawn"), \
                        patch.object(unit_check.unittest.defaultTestLoader, "discover", return_value=suite), \
                        patch.dict("os.environ", {"FORTIS_UNIT_PROGRESS": str(progress)}), \
                        patch("sys.stderr", new=io.StringIO()), redirect_stdout(output):
                    code = unit_check.main(["--jobs", "2", "--json"])
            finally:
                sys.path.remove(str(folder))
                for name in ("spawned_pass", "spawned_fail"):
                    sys.modules.pop(name, None)
            report = json.loads(output.getvalue())
            self.assertEqual((code, report["tests"], report["failures"], report["jobs"]), (1, 3, 1, 2))
            text = progress.read_text(encoding="utf-8").splitlines()
            lines = [l for l in text if not l.startswith("    |")]
            self.assertEqual(sorted(l.split()[-1] for l in lines), ["spawned_fail", "spawned_pass"])
            self.assertTrue(any("FAIL" in l and l.endswith("spawned_fail") for l in lines))
            # the failing module's own report follows its line
            self.assertTrue(any(l.startswith("    |") and "deliberate" in l for l in text))

    def test_a_module_past_its_deadline_or_whose_worker_dies_is_reported_and_the_rest_still_run(self):
        # D-2187: one hanging module held its worker on macOS and Windows until the step's deadline and hid every later
        # result; now it is stopped at its own deadline with its threads' stacks, and a worker that dies is retried alone
        methods = [m for m in ("spawn", "fork") if m in unit_check.multiprocessing.get_all_start_methods()]
        for method in methods:
            with self.subTest(method=method), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
                folder = Path(directory)
                (folder / "watched_pass.py").write_text("import unittest\nclass P(unittest.TestCase):\n"
                                                        "    def test_one(self): pass\n", encoding="utf-8", newline="")
                (folder / "watched_hang.py").write_text("import time, unittest\nclass H(unittest.TestCase):\n"
                                                        "    def test_waits(self): time.sleep(120)\n", encoding="utf-8", newline="")
                (folder / "watched_dies.py").write_text("import os, unittest\nclass D(unittest.TestCase):\n"
                                                        "    def test_exits(self): os._exit(3)\n", encoding="utf-8", newline="")
                names = ("watched_pass", "watched_hang", "watched_dies")
                sys.path.insert(0, str(folder))
                try:
                    suite = unittest.TestSuite([unittest.defaultTestLoader.loadTestsFromName(n) for n in names])
                    output, progress = io.StringIO(), folder / "progress.txt"
                    started = time.monotonic()
                    with patch.object(unit_check, "start_method", return_value=method), \
                            patch.object(unit_check.unittest.defaultTestLoader, "discover", return_value=suite), \
                            patch.dict("os.environ", {"FORTIS_UNIT_PROGRESS": str(progress)}), \
                            patch("sys.stderr", new=io.StringIO()), redirect_stdout(output):
                        code = unit_check.main(["--jobs", "2", "--json", "--module-deadline", "3"])
                    elapsed = time.monotonic() - started
                finally:
                    sys.path.remove(str(folder))
                    for name in names:
                        sys.modules.pop(name, None)
                report = json.loads(output.getvalue())
                self.assertEqual((code, report["tests"], report["errors"]), (1, 1, 2))
                self.assertLess(elapsed, 90, "the hanging module was not stopped at its deadline")
                text = progress.read_text(encoding="utf-8").splitlines()
                lines = [l for l in text if not l.startswith("    |")]
                self.assertEqual(sorted(l.split()[-1] for l in lines), sorted(names))
                self.assertTrue(any(l.endswith("ok  watched_pass") for l in lines))
                self.assertTrue(any("FAIL" in l and l.endswith("watched_hang") for l in lines))
                self.assertTrue(any("FAIL" in l and l.endswith("watched_dies") for l in lines))
                # the hung module's report names its deadline and where its thread was waiting
                self.assertTrue(any("deadline of 3.0 s" in l for l in text), text)
                self.assertTrue(any(l.startswith("    |") and "watched_hang.py" in l and "test_waits" in l for l in text), text)
                self.assertTrue(any("ended without a result, also when it ran alone" in l for l in text), text)

    def test_vendor_union_keeps_windows_crates_without_requiring_libc_there(self):
        unix = {("libc", "1"): True}
        windows = {("windows-sys", "1"): False}
        with patch.object(vendor_tree, "unix_graph", return_value={"linux": unix}), \
                patch.object(vendor_tree, "cargo_metadata", return_value={}), \
                patch.object(vendor_tree, "external_graph", return_value=(windows, set())):
            self.assertEqual(vendor_tree.supported_graph(), unix | windows)

    def test_offline_vendor_reuses_verified_source_but_never_promotes_a_stub(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            root = Path(directory)
            vendor = root / "vendor"
            crate = vendor / "demo-1"
            crate.mkdir(parents=True)
            content = "[package]\nname = 'demo'\n"
            (crate / "Cargo.toml").write_text(content, encoding="utf-8", newline="")
            (crate / ".cargo-checksum.json").write_text(json.dumps({"package": "locked", "files": {
                "Cargo.toml": hashlib.sha256(content.encode()).hexdigest()}}), encoding="utf-8", newline="")
            (root / "build").mkdir()
            with patch.object(vendor_tree, "ROOT", str(root)), patch.object(vendor_tree, "VENDOR", str(vendor)), \
                    patch.object(vendor_tree, "lock_packages", return_value={("demo", "1"): "locked"}), \
                    patch.object(vendor_tree.glob, "glob", return_value=[]), \
                    patch.object(vendor_tree, "supported_graph", return_value={("demo", "1"): False}), \
                    patch.object(vendor_tree.vendor_patches, "apply"), \
                    patch.object(vendor_tree.urllib.request, "urlopen") as network:
                self.assertEqual(vendor_tree.write(offline=True), 0)
                self.assertEqual((crate / "Cargo.toml").read_text(encoding="utf-8"), content)
                (crate / "Cargo.toml").write_text("corrupted", encoding="utf-8", newline="")
                with self.assertRaisesRegex(ValueError, "--offline forbids a download"):
                    vendor_tree.write(offline=True)
                network.assert_not_called()

    def test_workflow_has_only_manual_and_v1_tag_triggers(self):
        text = (ROOT / ".github/workflows/tier1.yml").read_text(encoding="utf-8")
        triggers = text.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
        self.assertIn("tags: ['v1.*']", triggers)
        self.assertIn("workflow_dispatch:", triggers)
        for forbidden in ("pull_request", "branches:", "workflow_call", "schedule:"):
            self.assertNotIn(forbidden, triggers)
        self.assertIn("20261201", text)
        self.assertIn("if: needs.plan.outputs.hosts != '[]'", text)
        self.assertIn("include: ${{ fromJSON(needs.plan.outputs.hosts) }}", text)
        self.assertNotIn("windows-", text)                             # no tier-1 host (X-1348)
        # the quick tier's plan step resolves commits, which a shallow checkout lacks
        self.assertIn("fetch-depth: 0", text.split("\n  hosts:\n", 1)[1])
        # macos-14 is retired: GitHub refuses the job (D-2179)
        self.assertNotIn("='macos-14'", text)
        # X-1352: the owner's Mac takes jobs of the maintainers' repository alone, and no other workflow names it
        self.assertIn("          RUNNERS: ${{ github.repository == 'pickeringtech/fortis-internal' && (github.event_name != 'workflow_dispatch' || "
                      "inputs.runners == 'own') && 'own' || 'github' }}\n", text)
        for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
            if path.name != "tier1.yml":
                workflow = path.read_text(encoding="utf-8")
                self.assertFalse("self-hosted" in workflow or "fortis-macos-arm64" in workflow or "fortis-linux-arm64" in workflow, path.name)

    def plan(self, today, tags=(), **values):
        """Run tier1.yml's plan step in bash, with stubs for the date and for the tags on the commit: the hosts it plans."""
        text = (ROOT / ".github/workflows/tier1.yml").read_text(encoding="utf-8")
        step = text.split("        id: plan\n", 1)[1].split("        run: |\n", 1)[1].split("\n  hosts:\n", 1)[0]
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            stubs = Path(directory)
            for name, body in (("date", f"echo {today}"), ("git", "".join(f"echo {t}\n" for t in tags) or "true")):
                (stubs / name).write_text(f"#!/bin/sh\n{body}\n", encoding="utf-8", newline="")
                (stubs / name).chmod(0o755)
            output = stubs / "output"
            # the step's own variables alone: the suite also runs inside tier1.yml, whose MODE is another step's (D-2278)
            env = dict(PATH=f"{stubs}{os.pathsep}{os.environ['PATH']}", GITHUB_OUTPUT=str(output),
                       GITHUB_SHA="abc", **(dict(RELEASE_TAG="false", TAG="v1.0.0-rc.1", HOST="all") | values))
            result = subprocess.run(["bash", "-c", textwrap.dedent(step)], env=env, capture_output=True, text=True, timeout=30, encoding="utf-8")
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            line = output.read_text(encoding="utf-8").strip()
        self.assertTrue(line.startswith("hosts="), line)
        rows = json.loads(line[len("hosts="):])
        self.modes = {row["host"]: row["mode"] for row in rows}
        self.runners = {row["host"]: (row["runner"], row["own"]) for row in rows}
        return list(self.modes)

    @unittest.skipUnless(os.name == "posix", "runs the workflow's bash step with stub commands")
    def test_the_hosts_are_the_owners_runners_only_when_the_plan_is_told_so(self):
        # X-1352; RUNNERS is `own` in the maintainers' repository alone
        github = {"linux": ("ubuntu-24.04-arm", False), "macos": ("macos-15", False)}
        for values, runners in (({}, github), ({"RUNNERS": "github"}, github),
                                ({"RUNNERS": "own"}, {"linux": ("fortis-linux-arm64", True), "macos": ("fortis-macos-arm64", True)})):
            with self.subTest(values=values):
                self.assertEqual(self.plan("20261207", **values), ["linux", "macos"])
                self.assertEqual((self.runners, self.modes), (runners, {"linux": "quick", "macos": "build"}))

    @unittest.skipUnless(os.name == "posix", "runs the workflow's bash step with stub commands")
    def test_the_plan_reads_no_variable_of_the_job_the_suite_runs_in(self):
        with patch.dict("os.environ", MODE="quick", HELD="true", HOST="macos", RELEASE_TAG="true", TAG="v9.9.9", RUNNERS="own"):
            self.assertEqual(self.plan("20261207"), ["linux", "macos"])
        self.assertEqual(self.modes, {"linux": "quick", "macos": "build"})

    @unittest.skipUnless(os.name == "posix", "runs the workflow's bash step with stub commands")
    def test_plan_runs_no_host_before_december_or_twice_at_a_release(self):
        every = ["linux", "macos"]
        self.assertEqual(self.plan("20261130"), [])
        self.assertEqual(self.plan("20261201"), every)
        self.assertEqual(self.modes, {"linux": "quick", "macos": "build"})    # X-1348
        self.assertEqual(self.modes, tier1_release.HOSTS)
        self.assertEqual(self.plan("20261215", HOST="macos"), ["macos"])
        self.plan("20261215", MODE="build")
        self.assertEqual(self.modes, {"linux": "build", "macos": "build"})
        # a release's tag in the maintainers' repository: its candidate's run on this commit is the evidence
        release = dict(RELEASE_TAG="true", TAG="v1.0.0")
        self.assertEqual(self.plan("20261215", ("v1.0.0-rc.1", "v1.0.0-rc.2", "v1.0.0"), **release), [])
        self.assertEqual(self.plan("20261215", ("v1.0.0",), **release), every)
        self.assertEqual(self.plan("20261215", ("v1.0.1-rc.1", "v1.0.0"), **release), every)
        # the public repository's release run, which has no candidate run to rely on, verifies every host
        self.assertEqual(self.plan("20261215", ("v1.0.0-rc.1", "v1.0.0"), TAG="v1.0.0"), every)
        # a candidate's tag whose commit already has a run holding every host's passing report starts no host (X-1346)
        self.assertEqual(self.plan("20261215", TAG="v1.0.0-rc.2", HELD="true"), [])
        self.assertEqual(self.plan("20261215", TAG="v1.0.0-rc.2", HELD="false"), every)

    def test_release_reads_tier1_after_its_shards_and_keeps_its_triggers(self):
        text = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        self.assertIn('    tags: ["v[1-9]*"]\n  workflow_dispatch:\n', text.split("\npermissions:", 1)[0])
        job = text.split("\n  tier1-evidence:\n", 1)[1].split("\n\n", 1)[0]
        self.assertIn("needs: [guard, checks]", job)
        self.assertIn("tier1_release.py", job)
        self.assertIn("tier1-evidence]", text.split("\n  full:\n", 1)[1].split("\n", 1)[0])

    def test_release_requires_every_hosts_report_at_this_commit(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            folder = Path(directory)
            self.reports(folder)
            self.assertEqual(tier1_release.verify(folder, "abc"), [])
            self.assertTrue(tier1_release.verify(folder, "different"))
            for host, changes in (("linux", (("mode", "build"),)),
                                  ("macos", (("mode", "quick"), ("checks", []), ("checks", [dict(check="cargo-build", status="pass")]),
                                             ("checks", [dict(check="cargo-build", status="pass"), dict(check="cargo-test", status="fail")])))):
                file = folder / f"tier1-{host}/report.json"
                report = json.loads(file.read_text(encoding="utf-8"))
                for field, value in changes + (("machine", "x86_64"), ("verdict", "UNAVAILABLE")):
                    file.write_text(json.dumps(report | {field: value}), encoding="utf-8", newline="")
                    self.assertTrue(tier1_release.verify(folder, "abc"), (host, field, value))
                file.write_text(json.dumps(report), encoding="utf-8", newline="")
            self.assertEqual(tier1_release.verify(folder, "abc"), [])
            (folder / "tier1-linux/gate.json").unlink()
            self.assertTrue(tier1_release.verify(folder, "abc"))

    def test_the_build_mode_names_its_checks_and_its_host(self):
        # what tier1_release.py and the release record read of macOS's report (X-1348)
        calls = []

        def command(argv, log, seconds, cwd=None, host=None):
            calls.append([str(a) for a in argv])
            return {"command": [], "status": "pass", "exit": 0, "log": "x", "bytes": 0, "tail": []}
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory, patch.object(tier1, "command", side_effect=command), \
                patch.dict("os.environ", {"GITHUB_ACTIONS": "false"}), redirect_stdout(io.StringIO()), \
                patch.object(tier1, "ROOT", Path(directory)), patch.object(tier1.platform, "platform", return_value="this host"), \
                patch.object(tier1.subprocess, "run", return_value=unittest.mock.Mock(stdout="abc\n")):      # platform.platform() may run `file`
            self.assertEqual(tier1.main(["--mode", "build"]), 0)
            report = json.loads((Path(directory) / "build/tier1/report.json").read_text(encoding="utf-8"))
        self.assertEqual([c["check"] for c in report["checks"]], ["cargo-build", "cargo-test"])
        self.assertEqual((report["mode"], report["commit"], report["verdict"]), ("build", "abc", "PASS"))
        self.assertTrue(report["system"] and report["machine"])
        self.assertEqual(calls[1][-1], "conformance/tools/cargo_tests.py")       # the tests the gate's cargo-test step runs

    def reports(self, folder, commit="abc"):
        """Every host's passing report at COMMIT, as tier1.yml's hosts upload them."""
        for host, machine, mode in (("linux", "aarch64", "quick"), ("macos", "arm64", "build")):
            artifact = folder / f"tier1-{host}"
            artifact.mkdir(parents=True)
            report = dict(verdict="PASS", mode=mode, commit=commit, machine=machine, checks=[dict(check=c, status="pass") for c in ("cargo-build", "cargo-test")])
            (artifact / "report.json").write_text(json.dumps(report), encoding="utf-8", newline="")
            if mode == "quick":
                (artifact / "gate.json").write_text(json.dumps(dict(verdict="PASS", tier="quick", commit=commit, steps=[
                    dict(step=name, status="pass") for name in ("unit", "cargo-build-release", "cargo-test", "execute", "vm", "native", "parity")])), encoding="utf-8", newline="")

    def test_a_run_by_hand_at_the_commit_is_the_same_evidence_and_an_empty_tag_run_is_none(self):
        # X-1346: the candidate's tag run started no host (its commit had a run by hand on every host); the
        # release reads that run's reports, and a run whose reports are missing or fail is never the evidence
        runs = [dict(databaseId=2, status="completed", conclusion="success", event="push"),
                dict(databaseId=1, status="completed", conclusion="success", event="workflow_dispatch")]

        def gh(*args):
            if args[:2] == ("run", "list"):
                return json.dumps(runs)
            if args[:2] == ("run", "download") and args[2] == "1":
                self.reports(Path(args[args.index("--dir") + 1]))
                return ""
            raise subprocess.CalledProcessError(1, args, stderr="no valid artifacts found to download")

        for argv, wanted in ((["--seconds", "5"], "PASS (run 1, workflow_dispatch"), (["--existing"], "run 1 (workflow_dispatch) holds")):
            with self.subTest(argv=argv), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory, \
                    patch.object(tier1_release, "ROOT", Path(directory)), \
                    patch.dict("os.environ", GITHUB_SHA="abc", GITHUB_REPOSITORY="owner/repo"), \
                    patch.object(tier1_release, "gh", side_effect=gh), patch.object(tier1_release.time, "sleep"), \
                    redirect_stdout(io.StringIO()) as output:
                self.assertEqual(tier1_release.main(argv), 0)
                self.assertIn(wanted, output.getvalue())
        # no run holding the evidence: --existing says so, and the release fails once every run has completed
        runs[1]["conclusion"] = "failure"
        for argv in (["--existing"], ["--seconds", "5"]):
            with self.subTest(argv=argv, held=False), tempfile.TemporaryDirectory(dir=ROOT / "build") as directory, \
                    patch.object(tier1_release, "ROOT", Path(directory)), \
                    patch.dict("os.environ", GITHUB_SHA="abc", GITHUB_REPOSITORY="owner/repo"), \
                    patch.object(tier1_release, "gh", side_effect=gh), patch.object(tier1_release.time, "sleep"), \
                    redirect_stdout(io.StringIO()) as output:
                self.assertEqual(tier1_release.main(argv), 1)
                self.assertNotIn("PASS", output.getvalue())

    def released(self, argv, downloads, listed=None):
        """main(ARGV) against a `gh` whose downloads answer DOWNLOADS in turn (text: a failure's words; None: the reports) and which
        writes over no file, as the real one; its status, its output, the downloads asked for and the seconds it waited."""
        run = dict(databaseId=7, status="completed", conclusion="success", event="push")
        downloads, listed, asked, clock = list(downloads), list(listed or []), [], [0]

        def command(args, **_):
            words = None
            if args[1:3] == ["run", "list"]:
                words = listed.pop(0) if listed else None
                out = json.dumps([run])
            else:
                asked.append(args)
                folder, out = Path(args[args.index("--dir") + 1]), ""
                words = "openat gate.json: file exists" if list(folder.iterdir()) else downloads.pop(0) if len(downloads) > 1 else downloads[0]
                (self.reports(folder) if words is None else (folder / "tier1-macos").mkdir(exist_ok=True))
            if words is not None:
                raise subprocess.CalledProcessError(1, args, stderr=words)
            return subprocess.CompletedProcess(args, 0, out, "")

        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory, patch.object(tier1_release, "ROOT", Path(directory)), \
                patch.dict("os.environ", GITHUB_SHA="abc", GITHUB_REPOSITORY="owner/repo"), \
                patch.object(tier1_release.subprocess, "run", side_effect=command), \
                patch.object(tier1_release.time, "monotonic", side_effect=lambda: clock[0]), \
                patch.object(tier1_release.time, "sleep", side_effect=lambda s: clock.__setitem__(0, clock[0] + s)), \
                redirect_stdout(io.StringIO()) as output:
            status = tier1_release.main(argv)
        return status, output.getvalue(), len(asked), clock[0]

    THROTTLED = "error downloading tier1-linux: HTTP 503: 503 Egress is over the account limit. (https://example.invalid/x)"

    def test_a_refusal_by_githubs_storage_is_asked_again_and_is_no_verdict(self):
        # D-2297: at v1.0.1's release one 503 on a 20 KB report ended the job, and no release page was made
        status, output, asked, waited = self.released(["--seconds", "9000"], [self.THROTTLED] * 30 + [None])
        self.assertEqual((status, asked, waited), (0, 31, 900), output)     # 15 minutes of it, as on 30 October 2026
        self.assertIn("GitHub gave no answer, asking again: run 7: error downloading tier1-linux: HTTP 503", output)
        # and where the list of runs is what fails
        status, output, asked, _ = self.released(["--seconds", "9000"], [None], ["HTTP 502: Bad Gateway", "connection reset by peer"])
        self.assertEqual((status, asked), (0, 1), output)

    def test_a_refusal_without_end_fails_and_says_that_the_evidence_is_unread(self):
        status, output, _, waited = self.released(["--seconds", "9000"], [self.THROTTLED])
        self.assertEqual((status, waited), (1, tier1_release.PATIENCE), output)
        self.assertIn("FAIL: GitHub gave no answer for 30 minutes, so the evidence is unread", output)

    def test_an_answer_is_judged_once_and_never_asked_again(self):
        for words in ("no valid artifacts found to download", "HTTP 404: Not Found", "HTTP 403: Resource not accessible by integration"):
            with self.subTest(words=words):
                status, output, asked, waited = self.released(["--seconds", "9000"], [words, None])
                self.assertEqual((status, asked, waited), (1, 1, 0), output)
                self.assertIn(words, output)

    def test_the_plan_asks_three_times_at_most(self):
        status, output, asked, _ = self.released(["--existing"], [self.THROTTLED, None])
        self.assertEqual((status, asked), (0, 2), output)
        status, output, asked, waited = self.released(["--existing"], [self.THROTTLED])
        self.assertEqual((status, asked, waited), (1, 3, 40), output)

    def test_release_wait_expires_and_never_dispatches(self):
        with patch.dict("os.environ", GITHUB_SHA="abc", GITHUB_REPOSITORY="owner/repo"), \
                patch.object(tier1_release.time, "monotonic", side_effect=[0, 0, 1, 2]), \
                patch.object(tier1_release.time, "sleep"), patch.object(tier1_release, "gh", return_value="[]") as gh, \
                redirect_stdout(io.StringIO()) as output:
            self.assertEqual(tier1_release.main(["--seconds", "1"]), 1)
        self.assertIn("TIMEOUT", output.getvalue())
        self.assertEqual(gh.call_args.args[:2], ("run", "list"))
