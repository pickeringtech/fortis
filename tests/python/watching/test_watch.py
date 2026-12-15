"""`--watch` (X-1370; conformance/tools/watch.py), without a Fortis program: what is watched and how it is compared, when a
round starts, what becomes of a child and of what it starts, and the words that are refused. test_watch_command.py
runs the command itself."""
import contextlib
import io
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest import mock

from support import ROOT
import importlib.machinery
import importlib.util
import watch

POSIX = unittest.skipUnless(os.name == "posix", "--watch needs Linux or macOS")
MANIFEST = "schema: fortis.project/v1\nname: {}\nversion: 1.0.0\nentry: main\n"
LIMIT = 60                      # seconds a test waits for an event that it knows will come


def fortis():
    loader = importlib.machinery.SourceFileLoader("fortis_command", str(ROOT / "bin" / "fortis"))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    loader.exec_module(module)
    return module


def write(path, text):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="")
    return path


def until(what, holds):
    deadline = time.monotonic() + LIMIT
    while not holds():
        if time.monotonic() > deadline:
            raise AssertionError(f"waited {LIMIT} s for {what}")
        time.sleep(0.02)


class InputsTest(unittest.TestCase):
    """What is watched is what the command reads, by its contents."""

    def setUp(self):
        self.enclosing = fortis().enclosing_package
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name).resolve()
        self.shop = self.base / "shop"
        write(self.shop / "project.yaml", MANIFEST.format("shop") + 'dependencies:\n  fortis: "1.0"\n  prices: "1.0.0"\n')
        self.main = write(self.shop / "src" / "main.ft", "main")
        write(self.shop / "src" / "deep" / "er.ft", "deeper")
        write(self.shop / "tests" / "main.ft", "its tests")
        write(self.base / "prices" / "project.yaml", MANIFEST.format("prices"))
        write(self.base / "prices" / "src" / "main.ft", "prices")

    def inputs(self, cmd="check", target=None, **kw):
        return watch.Inputs(cmd, [str(target or self.shop)], self.enclosing, **kw)

    def names(self, inputs):
        return sorted(Path(p).relative_to(self.base).as_posix() for p in inputs.look())

    def test_a_package_its_tests_and_what_it_depends_on(self):
        everything = ["prices/project.yaml", "prices/src/main.ft", "shop/project.yaml", "shop/src/deep/er.ft", "shop/src/main.ft", "shop/tests/main.ft"]
        self.assertEqual(self.names(self.inputs()), everything)
        self.assertEqual(self.names(self.inputs(target=self.main)), everything)          # a module is its package's
        write(self.shop / "fortis.lock", "")
        self.assertIn("shop/fortis.lock", self.names(self.inputs()))

    def test_a_folder_named_fortis_is_not_the_standard_package(self):
        before = self.names(self.inputs())
        write(self.base / "fortis" / "tests" / "big.ft", "the toolchain's own checkout, beside the package")
        self.assertEqual(self.names(self.inputs()), before)

    def test_run_does_not_watch_the_tests(self):
        self.assertNotIn("shop/tests/main.ft", self.names(self.inputs("run", tests=False)))

    def test_output_and_other_files_are_not_watched(self):
        before = self.inputs().look()
        for name in ("build/bin/shop", "build/gen.ft", "target/x.ft", "README.md", "src/notes.txt", ".fortis/corpus/a.json", "src/.main.ft.swp"):
            write(self.shop / name, "output")
        self.assertEqual(self.inputs().look(), before)

    def test_new_deleted_and_renamed_files_count(self):
        inputs = self.inputs()
        first = inputs.look()
        write(self.shop / "src" / "new.ft", "new")
        second = inputs.look()
        self.assertEqual(Path(watch.difference(first, second)).name, "new.ft added")
        os.rename(self.shop / "src" / "new.ft", self.shop / "src" / "other.ft")
        third = inputs.look()
        self.assertEqual(Path(watch.difference(second, third)).name, "other.ft added and 1 more file")
        os.unlink(self.shop / "src" / "other.ft")
        self.assertEqual(Path(watch.difference(third, inputs.look())).name, "other.ft removed")
        self.assertEqual(inputs.look(), first)

    def test_contents_decide_and_not_times(self):
        inputs = self.inputs()
        before = inputs.look()
        os.utime(self.main)
        write(self.main, "main")                                          # saved without a change
        self.assertEqual(inputs.look(), before)
        new = write(self.shop / "src" / "main.tmp", "main")               # as an editor saves: a new file put in its place
        os.replace(new, self.main)
        self.assertEqual(inputs.look(), before)
        for text in ("mai2", "mai3", "mai4"):                             # the same size, within one tick of the clock
            stamp = os.stat(self.main)
            write(self.main, text)
            os.utime(self.main, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))
            now = inputs.look()
            self.assertEqual(Path(watch.difference(before, now)).name, "main.ft changed")
            before = now

    def test_an_old_file_is_not_read_again(self):
        inputs = self.inputs()
        with mock.patch.object(watch, "FRESH_S", 0):                      # as if every file here were saved long ago
            inputs.look()
            with mock.patch("builtins.open", side_effect=AssertionError("read again")):
                self.assertEqual(len(inputs.look()), 6)

    def test_a_dependency_counts_from_when_the_manifest_names_it(self):
        inputs = self.inputs()
        manifest = self.shop / "project.yaml"
        whole = manifest.read_text(encoding="utf-8")
        inputs.look()
        write(manifest, whole.replace('  prices: "1.0.0"\n', ""))
        self.assertNotIn("prices/src/main.ft", self.names(inputs))
        write(manifest, "name: [")                                        # a manifest with a fault still has its sources watched
        self.assertIn("shop/src/main.ft", self.names(inputs))
        write(manifest, whole)
        self.assertIn("prices/src/main.ft", self.names(inputs))

    def test_test_watches_the_snapshots_that_it_compares(self):
        write(self.shop / "tests" / "snapshots" / "main.page.txt", "page")
        self.assertIn("shop/tests/snapshots/main.page.txt", self.names(self.inputs("test")))
        self.assertNotIn("shop/tests/snapshots/main.page.txt", self.names(self.inputs("check")))
        alone = write(self.base / "alone.ft", "alone")
        write(self.base / "snapshots" / "alone.page.txt", "page")
        write(self.base / "snapshots" / "other.page.txt", "another file's")
        self.assertEqual(self.names(self.inputs("test", alone)), ["alone.ft", "snapshots/alone.page.txt"])

    @POSIX
    def test_a_pipe_is_never_opened(self):
        os.mkfifo(self.shop / "src" / "pipe.ft")                          # to open it would wait for a writer
        self.assertIn("shop/src/pipe.ft", self.names(self.inputs()))


class Script:
    """A watcher whose files and clock are a script: at each look, what the files hold from that moment on."""

    def __init__(self, *changes):
        self.now, self.changes, self.homes = 0.0, changes, {}
        self.watcher = watch.Watcher("check", [], self, False, False)
        self.watcher.given = {"a.ft": "old"}

    def look(self):
        return [{"a.ft": "old"}, *(held for at, held in self.changes if at <= self.now)][-1]

    def pause(self, seconds):
        self.now += seconds
        if self.now > 100:
            self.watcher.stops.append(signal.SIGINT)

    def settled(self):
        with mock.patch.object(watch.time, "monotonic", lambda: self.now), mock.patch.object(self.watcher, "pause", self.pause), \
                mock.patch.object(watch, "unread", lambda: False):
            return self.watcher.settled()


class SettledTest(unittest.TestCase):
    """When a change is taken."""

    def test_a_change_is_taken_after_quiet(self):
        script = Script((5, {"a.ft": "new"}))
        self.assertEqual(script.settled(), {"a.ft": "new"})
        self.assertLess(script.now, 5 + watch.LOOK_S + 2 * watch.QUIET_S)
        self.assertGreaterEqual(script.now, 5 + watch.QUIET_S)

    def test_a_burst_of_saves_is_one_change(self):
        saves = [(5 + i * 0.06, {"a.ft": f"new {i}"}) for i in range(20)]
        self.assertEqual(Script(*saves).settled(), {"a.ft": "new 19"})

    def test_an_editors_rename_is_one_change(self):
        self.assertEqual(Script((5, {}), (5.05, {"a.ft": "new"})).settled(), {"a.ft": "new"})

    def test_a_burst_that_ends_where_it_began_is_none(self):
        self.assertIsNone(Script((5, {"a.ft": "new"}), (5.05, {}), (5.1, {"a.ft": "old"})).settled())

    def test_files_that_never_rest_are_taken_all_the_same(self):
        script = Script(*((5 + i * 0.05, {"a.ft": f"new {i}"}) for i in range(1000)))
        self.assertIsNotNone(script.settled())
        self.assertLess(script.now, 5 + watch.LOOK_S + watch.RESTLESS_S + watch.QUIET_S)

    def test_a_change_made_during_a_round_is_not_lost(self):
        script = Script((0, {"a.ft": "saved while the last round ran"}))
        self.assertEqual(script.settled(), {"a.ft": "saved while the last round ran"})


@POSIX
class ChildTest(unittest.TestCase):
    """What becomes of a child, and of what it starts."""

    # it ignores SIGTERM or not, starts a child of its own that ignores it, says the two process numbers, and waits
    PROGRAM = """if True:
        import os, signal, subprocess, sys, time
        if sys.argv[1] == "ignores":
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
        below = subprocess.Popen([sys.executable, "-c", "import signal, time; signal.signal(signal.SIGTERM, signal.SIG_IGN); print('up', flush=True); time.sleep(600)"], stdout=subprocess.PIPE)
        below.stdout.readline()
        with open(sys.argv[2] + ".new", "w", encoding="utf-8", newline="") as f:
            f.write(str(below.pid))
        os.rename(sys.argv[2] + ".new", sys.argv[2])
        if sys.argv[1] == "ends":
            sys.exit(7)
        time.sleep(600)
        """

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.said = Path(folder.name) / "pid"

    def start(self, how):
        child = watch.Child([sys.executable, "-c", self.PROGRAM, how, str(self.said)])
        self.addCleanup(child.finish)
        until("the child to say its number", self.said.exists)
        return child, int(self.said.read_text(encoding="utf-8"))

    def assert_gone(self, pid):
        def gone():
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                return True
            # ended, and left for process 1 to reap
            state = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True, encoding="utf-8", timeout=LIMIT).stdout
            return not state.strip() or state.strip().startswith("Z")
        until(f"process {pid} to be gone", gone)

    def test_what_a_child_started_ends_with_it(self):
        child, below = self.start("ends")
        until("the child to end", child.ended)
        os.kill(below, 0)                                                 # it is still there
        self.assertEqual(child.finish(), 7)
        self.assert_gone(below)

    def stop(self, how, seconds):
        child, below = self.start(how)
        watcher = watch.Watcher("run", [], None, False, False)
        began = time.monotonic()
        with mock.patch.object(watch, "STOP_S", seconds):
            with watcher:
                watcher.program = child
        self.assertIsNotNone(child.status)
        self.assert_gone(below)
        return child, time.monotonic() - began

    def test_a_program_that_stops_when_asked_is_not_waited_for(self):
        child, took = self.stop("stops", 3 * LIMIT)
        self.assertEqual(child.status, -signal.SIGTERM)
        self.assertLess(took, 2 * LIMIT)

    def test_a_program_that_ignores_the_signal_is_ended(self):
        child, took = self.stop("ignores", 0.3)
        self.assertEqual(child.status, -signal.SIGKILL)
        self.assertGreaterEqual(took, 0.3)

    def test_a_reaped_child_is_never_signalled(self):
        child, _ = self.start("ends")
        until("the child to end", child.ended)
        child.finish()
        with mock.patch.object(os, "killpg", side_effect=AssertionError("its number may be another's now")):
            child.signal(signal.SIGTERM)
            self.assertEqual(child.finish(), 7)

    def test_a_host_without_waitid_learns_the_end_from_the_kernels_queue(self):
        events = []
        queue = SimpleNamespace(control=lambda changes, most, timeout=None: [events.append(c) for c in changes] if changes else (["ended"] if len(events) > 1 else []), close=lambda: None)
        fake = SimpleNamespace(kqueue=lambda: queue, kevent=lambda *a: a, KQ_FILTER_PROC="process", KQ_EV_ADD="add", KQ_NOTE_EXIT="exit")
        without = SimpleNamespace(**{k: getattr(os, k) for k in ("killpg",)})
        with mock.patch.object(watch, "select", fake), mock.patch.object(watch, "os", without):
            child = watch.Child([sys.executable, "-c", "pass"])
            self.assertEqual(events, [(child.pid, "process", "add", "exit")])
            self.assertFalse(child.ended())
            events.append("the child has ended")
            self.assertTrue(child.ended())
            child.process.wait(LIMIT)
            self.assertEqual(child.finish(), 0)


@POSIX
class DaemonTest(unittest.TestCase):
    """`check --watch DIR` asks the daemon, here a stand-in whose records are the texts that it is given."""

    STAND_IN = """#!{}
import json, os, sys, time
for line in sys.stdin:
    request = json.loads(line)
    text = request.get("text", open(os.path.join(sys.argv[1], "src", "a.ft")).read() if request["op"] == "open" else "")
    if "thinks" in text:
        time.sleep(600)
    if "crashes" in text:
        sys.exit(1)
    reply = {{"ok": "refused" not in text, "records": [request["op"] + " " + text]}}
    if request["op"] == "open":
        reply["modules"] = ["../prices/src/p.ft", "src/a.ft"]
    print(json.dumps(reply), flush=True)
"""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.package = Path(folder.name)
        stand_in = write(self.package / "stand-in", self.STAND_IN.format(sys.executable))
        stand_in.chmod(0o755)
        patch = mock.patch.object(watch, "DAEMON", str(stand_in))
        patch.start()
        self.addCleanup(patch.stop)
        self.watcher = watch.Watcher("check", ["check", str(self.package)], None, False, False, str(self.package))

    def round(self, text):
        write(self.package / "src" / "a.ft", text)
        return self.watcher.from_daemon()

    def test_each_round_is_the_text_on_disk(self):
        with self.watcher:
            self.assertEqual(self.round("one"), ["open one"])
            self.assertEqual(self.round("two" * 200_000), ["edit " + "two" * 200_000])      # more than a socket holds at once
            daemon = self.watcher.daemon
            self.assertEqual(self.round("three"), ["edit three"])
        self.assertIsNotNone(daemon.status)                               # it ends with the watcher

    def test_a_package_that_it_refuses_is_the_plain_commands_from_then_on(self):
        with self.watcher:
            self.assertIsNone(self.round("refused"))
            self.assertIsNone(self.watcher.package)
            self.assertIsNone(self.watcher.daemon)

    def test_a_daemon_that_ends_is_started_again_at_the_next_round(self):
        with self.watcher:
            self.assertEqual(self.round("one"), ["open one"])
            self.assertIsNone(self.round("crashes"))                      # this round is the plain command's
            self.assertEqual(self.round("two"), ["open two"])
            (self.package / "src" / "a.ft").write_bytes(b"\xff")          # no text to give it
            with mock.patch.object(watch.Watcher, "answer", return_value={"ok": True, "records": ["whole"], "modules": []}) as asked:
                self.assertEqual(self.watcher.from_daemon(), ["whole"])
            self.assertEqual(asked.call_args.args, ({"op": "open"},))
            self.assertIsNone(self.watcher.daemon)                        # no module to give it at the next round

    def test_ctrl_c_does_not_wait_for_it(self):
        with self.watcher:
            self.round("one")
            threading.Timer(0.3, os.kill, (os.getpid(), signal.SIGINT)).start()
            self.assertIsNone(self.round("thinks"))
            self.assertEqual(self.watcher.stops, [signal.SIGINT])

    def test_a_package_alone_goes_to_it(self):
        seen = []

        class Seen(Exception):
            pass

        def stop(*a):
            seen.append(a[5])
            raise Seen

        for rest in (["PACKAGE"], ["--lint-level", "strict", "PACKAGE"], ["PACKAGE", "PACKAGE"], [str(ROOT / "examples" / "01_hello.ft")]):
            with mock.patch.object(watch, "Watcher", stop), self.assertRaises(Seen):
                watch.main("check", [str(self.package) if w == "PACKAGE" else w for w in rest], [], None, False, lambda path: None)
        self.assertEqual(seen, [str(self.package), None, None, None])
        # two spellings of one path that name two packages: `fortis check` refuses them
        away = write(self.package / "away" / "in" / "x", "").parent
        os.symlink(away, self.package / "link")
        write(self.package / "away" / "project.yaml", "")
        with mock.patch.object(watch, "Watcher", stop), self.assertRaises(Seen):
            watch.main("check", [str(self.package / "link") + "/.."], [], None, False, lambda path: None)
        self.assertIsNone(seen[-1])


class WordsTest(unittest.TestCase):
    """The command's words: where `--watch` is read, and what it does not go with."""

    def setUp(self):
        self.command = fortis()

    def refused(self, *argv):
        err = io.StringIO()
        with contextlib.redirect_stderr(err), mock.patch.object(watch, "Watcher", side_effect=AssertionError("it watches")):
            self.assertEqual(self.command.main(list(argv)), 2)
        self.assertEqual(err.getvalue().count("\n"), 1)
        return err.getvalue()

    @POSIX
    def test_what_it_does_not_go_with(self):
        hello = str(ROOT / "examples" / "01_hello.ft")
        for argv in (["test", "--watch", "--update-snapshots", hello], ["test", hello, "--mutants", "--watch"],
                     ["test", "--mutants-limit", "3", hello, "--watch"], ["run", "--watch", "--inventory", hello]):
            self.assertIn(f"fortis {argv[0]}: --watch does not go with --", self.refused(*argv))

    @POSIX
    def test_wrong_words(self):
        self.assertIn("a source file or package is required", self.refused("check", "--watch"))
        self.assertIn("a source file or package is required", self.refused("run", "--watch", "--", "x"))
        self.assertIn("no such file or directory", self.refused("check", "--watch", "no/such.ft"))
        self.assertIn("no such file or directory", self.refused("check", "--wacth", "--watch", "."))
        self.assertIn("that can be read again", self.refused("check", "--watch", os.devnull))

    def test_windows_is_refused_in_a_sentence(self):
        err = io.StringIO()
        with contextlib.redirect_stderr(err), mock.patch.object(watch, "os", SimpleNamespace(name="nt")):
            self.assertEqual(watch.main("check", ["."], [], None, False, None), 2)
        self.assertEqual(err.getvalue(), "fortis check: --watch needs Linux or macOS\n")

    def test_run_reads_it_before_the_path_alone(self):
        words = self.command.program_arguments
        self.assertEqual(words(["run", "--watch", "a.ft", "b"]), (["run", "--watch", "a.ft"], ["b"]))
        self.assertEqual(words(["run", "--vm", "--watch", "a.ft", "--", "--watch"]), (["run", "--vm", "--watch", "a.ft"], ["--watch"]))
        # v1.0.1 gave the program this argument, and it still has it
        self.assertEqual(words(["run", "a.ft", "--watch"]), (["run", "a.ft"], ["--watch"]))

    def test_the_round_is_the_command_without_it(self):
        seen = []
        with mock.patch.object(watch, "main", lambda *a: seen.append(a[:5]) or 0):
            self.command.main(["test", "--format", "json", "--watch", "shop", "--no-check", "till"])
            self.command.main(["run", "--watch", "--vm", "shop", "--", "--watch", "x"])
        self.assertEqual(seen, [("test", ["shop", "till"], [], "json", True), ("run", ["--vm", "shop"], ["--watch", "x"], None, False)])

    def test_python_is_started_as_it_was_for_the_watcher(self):
        show = "import sys; sys.path.insert(0, sys.argv[1]); import watch; print(watch.command(['check', '.'])[1:-3], watch.command(['run'], held=True)[-2:])"
        for flags in ([], ["-I"], ["-I", "-X", "pycache_prefix=/of/mine"]):
            ran = subprocess.run([sys.executable, "-B", *flags, "-c", show, str(ROOT / "conformance" / "tools")], capture_output=True, text=True, encoding="utf-8", timeout=LIMIT,
                                 env={k: v for k, v in os.environ.items() if k != "PYTHONPYCACHEPREFIX"})
            self.assertEqual(ran.stdout, f"{flags} {[str(ROOT / 'conformance' / 'tools' / 'watch.py'), 'run']}\n", ran.stderr)

    def test_help_has_it(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(self.command.main(["check", "--watch", "--help"]), 0)
        self.assertIn("fortis check|test|run --watch", out.getvalue())


if __name__ == "__main__":
    unittest.main()
