"""The gate's tools start the toolchain exactly as before on POSIX, and portably on Windows (D-1789, X-1234), and
ask a served program to stop as an operator does on each host (D-1794, X-1232)."""
import re
import signal
import subprocess
import sys
import unittest
from unittest import mock

from support import ROOT  # first: it puts the gate's tools on the path
import hostcmd

SCRIPT = str(ROOT / "bin" / "fortis")
FORTISC = str(ROOT / "compiler" / "target" / "release" / "fortisc")


class Commands(unittest.TestCase):
    def test_posix_commands_are_the_programs_themselves(self):
        for host in ("linux", "darwin"):
            for program in (SCRIPT, ROOT / "bin" / "fortis", "bin/fortis", FORTISC):
                self.assertEqual(hostcmd.command(program, host), [str(program)], (host, program))
            self.assertEqual(hostcmd.executable(FORTISC, host), FORTISC)
            with mock.patch.object(hostcmd.shutil, "which", lambda name: f"/usr/bin/{name}"):
                self.assertEqual(hostcmd.deadline("--foreground", "--kill-after=5s", "180s", host=host),
                                 ["timeout", "--foreground", "--kill-after=5s", "180s"])
                self.assertEqual(hostcmd.deadline("10m", host=host), ["timeout", "10m"])

    def test_a_posix_host_without_coreutils_timeout(self):
        # D-2211: macOS's base system has no `timeout`; Homebrew's coreutils names it `gtimeout`; with neither the
        # caller's Python deadline bounds the child, as on Windows, and `watch` stands in for the wrapper
        only = lambda *names: (lambda name: f"/opt/bin/{name}" if name in names else None)  # noqa: E731
        with mock.patch.object(hostcmd.shutil, "which", only("gtimeout")):
            self.assertEqual(hostcmd.deadline("10m", host="darwin"), ["gtimeout", "10m"])
            self.assertIsNone(hostcmd.watch(Watch.Process(), 0.01, host="darwin"))
        with mock.patch.object(hostcmd.shutil, "which", only()):
            self.assertEqual(hostcmd.deadline("10m", host="darwin"), [])
            process = Watch.Process()
            hostcmd.watch(process, 0.01, host="darwin").join(10)
            self.assertEqual(process.killed, 1)

    def test_windows_runs_the_script_through_the_interpreter(self):
        python = "C:\\hosted tool\\Python\\3.12\\x64\\python.exe"
        for script in ("C:\\a\\fortis\\bin\\fortis", "C:/a/fortis/bin/fortis", "bin/fortis"):
            self.assertEqual(hostcmd.command(script, "win32", python), [python, "-I", script])
        self.assertEqual(hostcmd.command("bin/fortis", "win32"), [sys.executable, "-I", "bin/fortis"])

    def test_windows_executables_take_the_suffix_once(self):
        self.assertEqual(hostcmd.command("C:/a/compiler/target/release/fortisc", "win32"),
                         ["C:/a/compiler/target/release/fortisc.exe"])
        for named in ("C:/a/fortisc.exe", "C:/a/FORTISC.EXE"):
            self.assertEqual(hostcmd.executable(named, "win32"), named)
            self.assertEqual(hostcmd.command(named, "win32"), [named])

    def test_windows_has_no_timeout_wrapper(self):
        # System32's timeout.exe precedes PATH there and takes other arguments; the caller's deadline applies
        self.assertEqual(hostcmd.deadline("--foreground", "120s", host="win32"), [])
        self.assertTrue(hostcmd.windows("win32"))
        self.assertFalse(hostcmd.windows("linux"))


class Watch(unittest.TestCase):
    class Process:
        """A stand-in for Popen: poll() and kill()."""
        def __init__(self, code=None):
            self.code, self.killed = code, 0

        def poll(self):
            return self.code

        def kill(self):
            self.killed += 1
            self.code = -9

    def test_posix_starts_no_timer(self):
        # coreutils `timeout` already bounds the process there
        with mock.patch.object(hostcmd.shutil, "which", lambda name: f"/usr/bin/{name}"):
            self.assertIsNone(hostcmd.watch(self.Process(), 0.01, host="linux"))

    def test_windows_kills_a_process_still_running_at_its_deadline(self):
        process = self.Process()
        timer = hostcmd.watch(process, 0.01, host="win32")
        timer.join(10)
        self.assertEqual(process.killed, 1)

    def test_windows_leaves_a_finished_process_alone(self):
        process = self.Process(code=0)
        hostcmd.watch(process, 0.01, host="win32").join(10)
        self.assertEqual(process.killed, 0)

    def test_a_cancelled_timer_kills_nothing(self):
        process = self.Process()
        timer = hostcmd.watch(process, 5, host="win32")
        timer.cancel()
        timer.join(10)
        self.assertEqual(process.killed, 0)

    def test_the_timer_stops_a_real_child(self):
        child = subprocess.Popen([sys.executable, "-I", "-c", "import time; time.sleep(60)"])
        try:
            hostcmd.watch(child, 0.2, host="win32").join(10)
            self.assertIsNotNone(child.wait(10))
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()


class Shutdown(unittest.TestCase):
    class Process:
        """A stand-in for Popen: the signals sent to it."""
        def __init__(self):
            self.sent = []

        def send_signal(self, sig):
            self.sent.append(sig)

    def test_posix_starts_a_served_program_as_before_and_stops_it_with_sigterm(self):
        for host in ("linux", "darwin"):
            self.assertEqual(hostcmd.served(host), {})
            process = self.Process()
            hostcmd.shutdown(process, host)
            self.assertEqual(process.sent, [signal.SIGTERM])

    def test_windows_gives_a_served_program_its_own_group_and_stops_it_with_ctrl_break(self):
        # Windows's SIGTERM is TerminateProcess; Ctrl-Break to the program's own process group is a request it answers
        self.assertEqual(hostcmd.served("win32"), {"creationflags": 0x00000200})
        self.assertEqual(getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0x00000200), hostcmd.CREATE_NEW_PROCESS_GROUP)
        self.assertEqual(getattr(signal, "CTRL_BREAK_EVENT", 1), hostcmd.CTRL_BREAK_EVENT)
        process = self.Process()
        hostcmd.shutdown(process, "win32")
        self.assertEqual(process.sent, [hostcmd.CTRL_BREAK_EVENT])

    def test_a_real_served_child_on_this_host_stops_on_the_request(self):
        """The child takes the request this host sends as an orderly stop: it exits 0 from its own handler."""
        taken = "signal.SIGBREAK if sys.platform == 'win32' else signal.SIGTERM"
        child = subprocess.Popen([sys.executable, "-I", "-c",
                                  "import signal, sys, time\n"
                                  f"signal.signal({taken}, lambda *_: sys.exit(0))\n"
                                  "print('ready', flush=True)\n"
                                  "for _ in range(600):\n"
                                  "    time.sleep(0.1)\n"     # short sleeps: Windows runs a handler between them
                                  "sys.exit(3)"],
                                 stdout=subprocess.PIPE, text=True, encoding="utf-8", **hostcmd.served())
        try:
            self.assertEqual(child.stdout.readline().strip(), "ready")
            hostcmd.shutdown(child)
            self.assertEqual(child.wait(30), 0)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
            child.stdout.close()


class Reader(unittest.TestCase):
    """D-2219: a child's output read under a deadline on every host, select() on a pipe being POSIX's alone."""

    def test_bytes_then_a_deadline_then_the_end(self):
        child = subprocess.Popen([sys.executable, "-I", "-c",
                                  "import sys, time\nsys.stdout.write('one'); sys.stdout.flush()\n"
                                  "sys.stdin.readline()\nsys.stdout.write('two'); sys.stdout.flush()\n"],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        try:
            reader = hostcmd.Reader(child.stdout)
            self.assertEqual(reader.read(30), b"one")
            self.assertIsNone(reader.read(0.2), "nothing more until the child is told")
            child.stdin.write(b"go\n")
            child.stdin.flush()
            got = b""
            while (chunk := reader.read(30)):
                got += chunk
            self.assertEqual((got, chunk), (b"two", b""))
            self.assertEqual(reader.read(0), b"", "the end, again, at once")
            self.assertEqual(child.wait(30), 0)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
            child.stdin.close()
            child.stdout.close()


    @unittest.skipUnless(sys.platform.startswith("linux"), "a descriptor's number given to another pipe with dup2")
    def test_a_pipe_that_takes_the_closed_streams_number_is_never_read(self):
        # 1.1.0-rc.1's mcp step: the thread read the descriptor's number. A client's stream, collected once its
        # server had ended, freed that number while the thread was between reads; the next server's pipe took it, and
        # the old thread read the next server's answer, which that server's own reader never saw
        import os
        child = subprocess.Popen([sys.executable, "-I", "-c",
                                  "import sys\nsys.stdout.write('one'); sys.stdout.flush()\nsys.stdin.readline()\n"
                                  "sys.stdout.write('two'); sys.stdout.flush()\n"],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        number = child.stdout.fileno()
        other_r, other_w = os.pipe()
        try:
            reader = hostcmd.Reader(child.stdout)
            self.assertEqual(reader.read(30), b"one")
            # the stream is closed, as collecting it closes it, and another pipe is given its number
            child.stdout.close()
            os.dup2(other_r, number)
            os.write(other_w, b"another child's answer")
            child.stdin.write(b"go\n")
            child.stdin.flush()
            got = b""
            while (chunk := reader.read(30)):
                got += chunk
            self.assertEqual((got, chunk), (b"two", b""))
            self.assertEqual(os.read(number, 100), b"another child's answer")
            self.assertEqual(child.wait(30), 0)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
            child.stdin.close()
            for fd in (number, other_r, other_w):
                try:
                    os.close(fd)
                except OSError:
                    pass


class Tools(unittest.TestCase):
    """A regression guard over the gate's tools and the showcases' checks, which the showcase step runs: none wraps a
    child in coreutils `timeout` itself, and none runs the `bin/fortis` script as a program, so each keeps working
    where hostcmd says how (D-1789, D-1794)."""
    TOOLS = sorted([*(ROOT / "conformance" / "tools").glob("*.py"), *(ROOT / "examples" / "showcase").glob("*/check.py")])
    # a list display (not a subscript such as `record['timeout']`) whose first item is the program
    TIMEOUT = re.compile(r"""(?<![\w\])])\[\s*['"]timeout['"]\s*,""")
    SCRIPT = re.compile(r"""(?<![\w\])])\[\s*(?:str\(\s*(?:ROOT|root)\s*/\s*['"]bin/fortis['"]\s*\)"""
                        r"""|os\.path\.join\(\s*ROOT\s*,\s*['"]bin['"]\s*,\s*['"]fortis['"]\s*\)"""
                        r"""|str\(\s*FORTIS\s*\)|(?:docset\.)?FORTIS)\s*,""")

    def test_the_guard_reads_the_showcase_checks(self):
        self.assertIn(ROOT / "examples" / "showcase" / "v0.7.0-quotes" / "check.py", self.TOOLS)

    def test_no_tool_names_coreutils_timeout(self):
        # every tool and test under conformance/ and tests/python, not the gate's own alone (D-2275)
        files = {*self.TOOLS, *(ROOT / "conformance").glob("*/*.py"), *(ROOT / "tests" / "python").glob("*/*.py")}
        self.assertIn(ROOT / "conformance" / "lock" / "round3_walk_check.py", files)
        offenders = [p.relative_to(ROOT).as_posix() for p in sorted(files) if p.name not in ("hostcmd.py", "test_hostcmd.py")
                     and self.TIMEOUT.search(p.read_text(encoding="utf-8"))]
        self.assertEqual(offenders, [])

    def test_no_tool_runs_the_reference_script_as_a_program(self):
        offenders = [f"{p.name}: {m.group(0)}" for p in self.TOOLS
                     for m in self.SCRIPT.finditer(p.read_text(encoding="utf-8"))]
        self.assertEqual(offenders, [])

    def test_the_guards_see_the_old_forms(self):
        for old in ("['timeout', '10m', *command]", '["timeout", "25m", sys.executable]'):
            self.assertTrue(self.TIMEOUT.search(old), old)
        self.assertFalse(self.TIMEOUT.search("access[0]['timeout'] is True"))
        for old in ("[str(ROOT / 'bin/fortis'), 'run']", '[os.path.join(ROOT, "bin", "fortis"), "test"]',
                    "[str(FORTIS), 'test']", '[FORTIS, "run", prog]', '[docset.FORTIS, "build"]'):
            self.assertTrue(self.SCRIPT.search(old), old)
        for new in ('[sys.executable, "-I", FORTIS, "check"]', "[*hostcmd.command(ROOT / 'bin/fortis'), 'run']"):
            self.assertFalse(self.SCRIPT.search(new), new)


if __name__ == "__main__":
    unittest.main()


class Batches(unittest.TestCase):
    """D-2218: a corpus handed to one command fits Windows' command line (32,767 characters) in batches; POSIX keeps
    one command, as before."""

    def test_posix_keeps_one_batch(self):
        items = [f"conformance/programs/p{i:04d}.ft" for i in range(5000)]
        for host in ("linux", "darwin"):
            self.assertEqual(hostcmd.batches(["fortisc", "vm"], items, host), [items])

    def test_windows_batches_fit_the_limit_in_order(self):
        prefix = ["C:\\a b\\fortisc.exe", "check", "--json"]
        items = [f"conformance/programs/p{i:04d}.ft" for i in range(5000)]
        got = hostcmd.batches(prefix, items, "win32")
        self.assertGreater(len(got), 1)
        self.assertEqual([x for b in got for x in b], items)
        for b in got:
            self.assertLessEqual(len(subprocess.list2cmdline(prefix + b)), hostcmd.COMMAND_LINE)
        self.assertEqual(hostcmd.batches(prefix, items[:3], "win32"), [items[:3]])
        self.assertEqual(hostcmd.batches(prefix, [], "win32"), [[]])
        self.assertEqual(hostcmd.batches(prefix, ["x" * 40_000], "win32"), [["x" * 40_000]], "one item, however long")

    def test_runs_join_their_output_in_order_and_keep_the_first_failure(self):
        script = "import sys\nprint('run', *sys.argv[1:])\nsys.exit(3 if 'b' in sys.argv else 0)\n"
        prefix = [sys.executable, "-I", "-c", script]
        with mock.patch.object(hostcmd, "COMMAND_LINE", len(subprocess.list2cmdline(prefix)) + 3):
            got = hostcmd.run_batches(prefix, ["a", "b", "c"], "win32", capture_output=True, text=True, encoding="utf-8", timeout=60)
        self.assertEqual((got.stdout.splitlines(), got.returncode), (["run a", "run b", "run c"], 3))
        alone = hostcmd.run_batches(prefix, ["a", "c"], "linux", capture_output=True, text=True, encoding="utf-8", timeout=60)
        self.assertEqual((alone.stdout.splitlines(), alone.returncode), (["run a c"], 0))


@unittest.skipUnless(sys.platform.startswith("linux"), "Linux's RLIMIT_CPU and /proc")
class LoadTolerantBounds(unittest.TestCase):
    """A loaded machine stretches wall time without a child doing more: these bounds measure what a test means."""

    SPIN = "while True: pass"
    SLEEP = "import time; time.sleep({})"

    def test_a_child_is_stopped_by_the_cpu_it_spends_not_by_the_wall_clock(self):
        import time
        t = time.monotonic()
        spun = hostcmd.run_cpu_bounded([sys.executable, "-I", "-c", self.SPIN], 1, wall_seconds=60, capture_output=True)
        self.assertEqual(spun.returncode, -signal.SIGXCPU)
        self.assertLess(time.monotonic() - t, 30)
        # a child that waits, spending no CPU, outlives a CPU bound shorter than its wait
        slept = hostcmd.run_cpu_bounded([sys.executable, "-I", "-c", self.SLEEP.format(2) + "; print('done')"], 1,
                                        wall_seconds=60, capture_output=True, text=True, encoding="utf-8")
        self.assertEqual((slept.returncode, slept.stdout), (0, "done\n"))
        with self.assertRaises(subprocess.TimeoutExpired):
            hostcmd.run_cpu_bounded([sys.executable, "-I", "-c", self.SLEEP.format(30)], 1, wall_seconds=1, capture_output=True)

    def test_off_linux_the_wall_clock_bounds_as_before(self):
        with mock.patch.object(hostcmd.subprocess if hasattr(hostcmd, "subprocess") else subprocess, "run") as run:
            hostcmd.run_cpu_bounded(["x"], 30, host="darwin", capture_output=True)
        self.assertEqual(run.call_args.kwargs["timeout"], 30)

    def test_an_idle_child_ends_the_wait_and_a_working_one_does_not(self):
        idle = subprocess.Popen([sys.executable, "-I", "-c", self.SLEEP.format(60)])
        try:
            self.assertFalse(hostcmd.wait_working(idle, 1, wall_seconds=30))
        finally:
            idle.kill()
            idle.wait()
        # three seconds of computing, never idle for one second, then the end
        busy = subprocess.Popen([sys.executable, "-I", "-c", "import time\nt = time.monotonic()\nwhile time.monotonic() - t < 3: pass"])
        self.assertTrue(hostcmd.wait_working(busy, 1, wall_seconds=60))
        self.assertEqual(busy.returncode, 0)

    def test_the_progress_of_a_tree_counts_its_children(self):
        import os
        parent = subprocess.Popen([sys.executable, "-I", "-c",
                                   "import subprocess, sys; subprocess.run([sys.executable, '-I', '-c', 'import time; t = time.monotonic()\\nwhile time.monotonic() - t < 2: pass'])"])
        try:
            seen = []
            import time
            t = time.monotonic()
            while parent.poll() is None and time.monotonic() - t < 30:
                got = hostcmd.tree_progress(parent.pid)
                if got:
                    seen.append(got[0])
                time.sleep(0.2)
            self.assertGreater(max(seen), min(seen))            # the child's CPU, below the waiting parent
        finally:
            parent.kill()
            parent.wait()
        self.assertIsNone(hostcmd.tree_progress(os.getpid() + 10_000_000))


class Threads(unittest.TestCase):
    """What a server that has not answered is doing, thread by thread (1.1.0-rc.1's mcp step)."""

    def test_each_thread_is_read_from_its_stat_and_wchan(self):
        import os
        import tempfile
        rows = {"7": ("7 (fortisc) S 1 7 7 0 -1 0 0 0 0 0 250 50 0 0 20 0 3 0", "futex_wait_queue"),
                "9": ("9 (fortisc check) R 1 7 7 0 -1 0 0 0 0 0 100 0 0 0 20 0 3 0", "0"),
                "8": ("8 (a (b) c) S 1 7 7 0 -1 0 0 0 0 0 0 0 0 0 20 0 3 0", "")}
        with tempfile.TemporaryDirectory() as proc:
            for tid, (stat, wchan) in rows.items():
                os.makedirs(os.path.join(proc, "7", "task", tid))
                for name, text in (("stat", stat), ("wchan", wchan)):
                    with open(os.path.join(proc, "7", "task", tid, name), "w", encoding="utf-8", newline="") as f:
                        f.write(text)
            tick = os.sysconf("SC_CLK_TCK") if hasattr(os, "sysconf") else 100
            self.assertEqual(hostcmd.threads(7, proc), [f"fortisc S {300 / tick:.1f} s futex_wait_queue", "a (b) c S 0.0 s -",
                                                        f"fortisc check R {100 / tick:.1f} s -"])
            self.assertEqual(hostcmd.threads(8, proc), [])

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux's /proc")
    def test_a_child_that_sleeps_shows_asleep(self):
        child = subprocess.Popen([sys.executable, "-I", "-c", "import time; time.sleep(30)"])
        try:
            import time
            t = time.monotonic()
            while time.monotonic() - t < 20 and not any(" S " in r for r in hostcmd.threads(child.pid)):
                time.sleep(0.05)
            self.assertTrue(hostcmd.threads(child.pid))
            self.assertTrue(all(" S " in r for r in hostcmd.threads(child.pid)), hostcmd.threads(child.pid))
        finally:
            child.kill()
            child.wait()
        self.assertEqual(hostcmd.threads(child.pid), [])
