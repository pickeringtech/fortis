"""`fortis check|test|run --watch` itself (X-1370), with real files and real processes: on a terminal (pty) and through
pipes, on the reference toolchain. Every wait is for an event, under one generous deadline; every test ends by looking
for a process that names its folder, and finds none."""
import json
import os
from pathlib import Path
import re
import select
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.error
import urllib.request

from support import ROOT
import watch
from http_kit.test_backends import ATTEMPTS, PORT_UNAVAILABLE, free_port

LIMIT = 120                     # seconds a test waits for an event that it knows will come, on the slowest machine

HELLO = """import fortis.host { Console }

func main(console: Console, args: List[String]) {
  console.print("WORD ${args.count()}")
}

test "the word" {
  expect 1 + 1 == 2
}
"""
FAULT = HELLO.replace('"WORD ${args.count()}"', "1")

LONG = "".join(f"func f{i}(n: Int<0..9>) Int => n + {i}\n" for i in range(3000))        # a check of it takes a while

SERVICE = """import fortis.host { Network }
import fortis.http.server { PublicApi, RequestContext, get }

class State {}

@get("/word")
export PublicApi func word() String => "WORD"

@get("/slow")
export PublicApi func slow(request: RequestContext) Int {
  request.log.info("slow began")
  let mut n = 0
  for i in 1..1000000000 {
    n = i % 7
  }
  return n
}

application Probe {
  state: State
  routes: [word, slow]
}

try func main(network: Network) {
  Probe.run(network, port: PORT, state: State()) or fail
}
"""
MANIFEST = 'schema: fortis.project/v1\nname: probe\nversion: 1.0.0\nentry: main\ndependencies:\n  fortis: "1.0"\n'


def command_lines():
    """Each process's command line, by its number."""
    if os.path.isdir("/proc/self"):
        out = {}
        for pid in filter(str.isdigit, os.listdir("/proc")):
            try:
                out[int(pid)] = Path(f"/proc/{pid}/cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
            except OSError:
                pass
        return out
    listed = subprocess.run(["ps", "-Aww", "-o", "pid=,args="], capture_output=True, text=True, encoding="utf-8", timeout=LIMIT).stdout
    return {int(line.split()[0]): line for line in listed.splitlines() if line.strip()}


@unittest.skipUnless(os.name == "posix", "--watch needs Linux or macOS")
class WatchCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="fortis-watch-")
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name).resolve()
        self.file = self.folder / "hello.ft"
        self.process = self.terminal = None
        self.addCleanup(self.end)
        self.seen = {"out": b"", "err": b""}
        self.read_to = 0

    # ---- the command

    def start(self, *words, terminal=True, env=None):
        """Start `fortis WORDS` in the folder: on a terminal of its own, as a shell's foreground job, or with pipes."""
        argv = [sys.executable, "-I", str(ROOT / "bin" / "fortis"), *words]
        environment = {k: v for k, v in os.environ.items() if k not in ("NO_COLOR", "TERM")}
        environment.update({"TERM": "xterm"} if env is None else env)
        if terminal:
            self.terminal, theirs = os.openpty()
            # the new session takes the terminal as its own, so that it gets the terminal's Ctrl+C and its end
            taking = "import fcntl, os, sys, termios; fcntl.ioctl(0, termios.TIOCSCTTY, 0); os.execv(sys.argv[1], sys.argv[1:])"
            self.process = subprocess.Popen([sys.executable, "-I", "-c", taking, *argv], cwd=self.folder, env=environment,
                                            stdin=theirs, stdout=theirs, stderr=theirs, start_new_session=True)
            os.close(theirs)
            self.streams = {self.terminal: "out"}
        else:
            self.process = subprocess.Popen(argv, cwd=self.folder, env=environment, stdin=subprocess.DEVNULL,
                                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
            self.streams = {self.process.stdout.fileno(): "out", self.process.stderr.fileno(): "err"}

    def read(self, seconds=0.2):
        if not self.streams:
            time.sleep(seconds)                 # nothing left to read: wait without spinning a core (D-3030)
            return
        for fd in select.select(list(self.streams), [], [], seconds)[0]:
            try:
                data = os.read(fd, 65536)
            except OSError:
                data = b""                      # a terminal whose last process has gone, on Linux
            if not data:
                del self.streams[fd]
            self.seen[self.streams.get(fd, "out")] += data

    def shown(self, stream="out", colours=False):
        text = self.seen[stream].decode("utf-8", errors="replace").replace("\r\n", "\n")
        return text if colours else re.sub(r"\x1b\[[0-9;]*m", "", text)

    def until(self, what, stream="out"):
        """Wait for text that was not there at the last `until`, and give what came up to its end."""
        deadline = time.monotonic() + LIMIT
        while (at := self.shown(stream).find(what, self.read_to)) < 0:
            if time.monotonic() > deadline or (not self.streams and self.process.poll() is not None):
                raise AssertionError(f"`{what}` never came; since the last event: {self.shown(stream)[self.read_to:]!r}; all of standard error: {self.shown('err')!r}")
            self.read()
        since, self.read_to = self.read_to, at + len(what)
        return self.shown(stream)[since:self.read_to]

    def waited(self):
        """The command's status, once it has ended."""
        deadline = time.monotonic() + LIMIT
        while self.process.poll() is None:
            if time.monotonic() > deadline:
                raise AssertionError(f"the command did not end; it wrote {self.shown()!r}; {self.state()}")
            self.read(0.05)
        return self.process.returncode

    def state(self):
        """What the command's process is doing and which signals it holds, and every process of the folder, for a
        command that did not end (D-3030: a closed terminal's SIGHUP once went unanswered under load)."""
        try:
            status = Path(f"/proc/{self.process.pid}/status").read_text(encoding="utf-8", errors="replace").splitlines()
            held = "; ".join(line for line in status if line.split(":")[0] in ("State", "SigQ", "SigPnd", "ShdPnd", "SigBlk", "SigIgn", "SigCgt"))
            wchan = Path(f"/proc/{self.process.pid}/wchan").read_text(encoding="utf-8", errors="replace")
        except OSError:
            held, wchan = "no /proc", ""
        return f"process {self.process.pid}: {held}; waiting in {wchan or '?'}; the folder's processes: {self.ours()}"

    def interrupt(self):
        """Ctrl+C at the terminal."""
        os.write(self.terminal, b"\x03")

    def ours(self):
        return {pid: line for pid, line in command_lines().items() if self.folder.name in line}

    def until_processes(self, count):
        deadline = time.monotonic() + LIMIT
        while len(self.ours()) < count:
            if time.monotonic() > deadline:
                raise AssertionError(f"not {count} processes: {self.ours()}; the command wrote {self.shown()!r}")
            self.read(0.01)

    def assert_none_left(self):
        self.assertEqual(self.ours(), {})

    def end(self):
        """After a test that failed: end what it started, by the numbers that still name its folder."""
        if self.process is not None:
            if self.process.poll() is None:
                self.process.terminate()
                try:
                    self.process.wait(20)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait()
            for stream in (self.process.stdout, self.process.stderr):
                if stream is not None:
                    stream.close()
        if self.terminal is not None:
            os.close(self.terminal)
        self.process = self.terminal = None

    # ---- files

    def save(self, text, path=None):
        (path or self.file).write_text(text, encoding="utf-8", newline="")

    def save_as_an_editor(self, text):
        """A new file beside the old one, put in its place."""
        new = self.file.with_name(".hello.ft.swp~")
        new.write_text(text, encoding="utf-8", newline="")
        os.replace(new, self.file)


BUILT = unittest.skipUnless(os.path.isfile(watch.DAEMON), "the production compiler has not been built")


class CheckTest(WatchCase):
    def test_a_fault_its_correction_an_editors_save_and_a_burst(self):
        self.save(HELLO)
        self.start("check", "--watch", str(self.file))
        first = self.until("Ctrl+C ends it\n")
        self.assertRegex(first, r"hello\.ft: no findings\n\[\d\d:\d\d:\d\d\] check passed in \d+\.\d s; watching 1 file, Ctrl\+C ends it\n$")
        self.save(FAULT)
        self.assertRegex(self.until("check failed"), r"(?s)^.*error E-TYP-040.*\n\[[\d:]{8}\] hello\.ft changed: check failed$")
        self.save_as_an_editor(HELLO)
        self.until("hello.ft changed: check passed")
        os.utime(self.file)                     # a save without a change: no round
        self.save(HELLO)
        for i in range(30):
            self.save(FAULT + f"// {i}\n")
        self.save(HELLO + "// the last\n")
        rounds = self.until("check passed").count("changed: check")
        self.assertLess(rounds, 10)             # one, or a few where the machine let this test rest between its saves
        os.unlink(self.file)
        self.until("hello.ft removed: check ended with status 2")
        self.save(FAULT)
        self.until("hello.ft added: check failed")
        self.interrupt()
        self.assertEqual(self.waited(), 0)
        self.assertNotIn("\x1b[2J", self.shown(colours=True))
        self.assertIn("\x1b[1;31mfailed\x1b[0m", self.shown(colours=True))
        self.assert_none_left()

    def test_a_package_and_no_colour(self):
        self.save(MANIFEST, self.folder / "project.yaml")
        (self.folder / "src").mkdir()
        self.save(HELLO, self.folder / "src" / "main.ft")
        self.start("check", "--watch", ".", env={"TERM": "xterm", "NO_COLOR": "1"})
        self.until("watching 2 files")
        self.save(FAULT, self.folder / "src" / "other.ft")
        self.assertIn("src/other.ft added: check failed", self.until("check failed"))
        os.unlink(self.folder / "src" / "other.ft")
        self.until("src/other.ft removed: check passed")
        self.interrupt()
        self.assertEqual(self.waited(), 0)
        self.assertNotIn("\x1b", self.shown(colours=True))
        self.assert_none_left()

    @BUILT
    def test_the_daemons_rounds_are_the_plain_commands(self):
        package = self.folder / "shop"
        (package / "src").mkdir(parents=True)
        self.save(MANIFEST, package / "project.yaml")
        self.save(HELLO, package / "src" / "main.ft")
        main, other = package / "src" / "main.ft", package / "src" / "other.ft"
        steps = [lambda: self.save(FAULT, main), lambda: self.save("export func two() Int => 1.5\n", other), lambda: self.save(HELLO, main),
                 lambda: os.unlink(main), lambda: self.save("name: [\n", package / "project.yaml"),
                 lambda: (self.save(HELLO, main), self.save(MANIFEST, package / "project.yaml"))]
        self.start("check", "--watch", "--format", "text", str(package), terminal=False)
        self.until("shop: no findings (1 modules)\n")
        for step in steps:
            step()
            plain = subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), "check", "--format", "text", str(package)],
                                   cwd=self.folder, capture_output=True, text=True, encoding="utf-8", timeout=LIMIT).stdout
            self.assertIn("error", plain)
            self.until(plain)
        daemon, = [pid for pid, line in self.ours().items() if "fortisd" in line]
        os.kill(daemon, signal.SIGKILL)         # it is this test's: that round is the plain command's
        self.save(FAULT, main)
        self.until("main.ft:4:")
        self.until("other.ft:1:")
        self.process.send_signal(signal.SIGTERM)
        self.assertEqual(self.waited(), -signal.SIGTERM)
        self.assert_none_left()

    def test_through_pipes_there_are_records_alone(self):
        self.save(FAULT)
        self.start("check", "--watch", str(self.file), terminal=False)
        self.until("\n")
        self.save(FAULT.replace("func main", "func  main"))       # the same fault in another text: its record again
        self.until("\n")
        lines = self.shown().splitlines()
        self.assertEqual([json.loads(line)["code"] for line in lines], ["E-TYP-040"] * 2)
        self.process.send_signal(signal.SIGTERM)
        self.assertEqual(self.waited(), -signal.SIGTERM)
        while self.streams:
            self.read()
        self.assertEqual(self.shown("err"), "")
        self.assert_none_left()

    def test_ctrl_c_during_a_check(self):
        self.save(HELLO + LONG)
        self.start("check", "--watch", str(self.file))
        self.until_processes(2)                 # the watcher and its check
        self.interrupt()
        self.assertEqual(self.waited(), 0)
        self.assertNotIn("check passed", self.shown())
        self.assert_none_left()


    def test_wrong_words_have_the_usual_status(self):
        for words in (("check", "--watch"), ("check", "--watch", "none.ft"), ("test", "--watch", "--update-snapshots", ".")):
            self.start(*words, terminal=False)
            self.assertEqual(self.waited(), 2, words)
            self.end()


class TestTest(WatchCase):
    def test_tests_fail_and_then_pass(self):
        self.save(HELLO.replace("== 2", "== 3"))
        self.start("test", "--watch", str(self.file))
        self.assertIn("0 passed, 1 failed", self.until("tests failed"))
        self.save(HELLO)
        self.assertIn("1 passed, 0 failed", self.until("hello.ft changed: tests passed"))
        self.interrupt()
        self.assertEqual(self.waited(), 0)
        self.assert_none_left()


class RunTest(WatchCase):
    def test_a_program_that_ends_at_once(self):
        self.save(HELLO.replace("WORD", "one"))
        self.start("run", "--watch", str(self.file), "--", "--watch", "b")
        self.assertRegex(self.until("starts it again\n"), r"check passed in \d+\.\d s; started; watching 1 file, Ctrl\+C ends it\none 2\n\[[\d:]{8}\] the program ended with status 0; the next change starts it again\n$")
        self.save(FAULT)
        self.until("hello.ft changed: check failed")
        self.until("nothing runs\n")
        self.save(HELLO.replace("WORD", "two").replace("func main", "try func main").replace('count()}")\n', 'count()}")\n  let many = args.count() as Int<10..> or fail\n  console.print("${many}")\n'))
        self.until("two 2\n")
        self.until("the program ended with status 1; the next change starts it again\n")
        self.save(HELLO.replace("WORD", "three"))
        self.until("three 2\n")
        self.until("starts it again\n")
        self.assertEqual(self.shown().count("one 2"), 1)                               # never again by itself
        self.interrupt()
        self.assertEqual(self.waited(), 0)
        self.assert_none_left()


class ServiceTest(WatchCase):
    """A service under development (`run`): it answers through a fault, and then the new text answers."""

    def word(self):
        with urllib.request.urlopen(f"http://127.0.0.1:{self.port}/word", timeout=LIMIT) as answer:
            return json.loads(answer.read())

    def until_word(self, word):
        deadline = time.monotonic() + LIMIT
        while True:
            self.read(0.02)
            try:
                if self.word() == word:
                    return
            except (OSError, urllib.error.URLError):
                pass
            if time.monotonic() > deadline or self.process.poll() is not None or "nothing runs" in self.shown() or PORT_UNAVAILABLE in self.shown():
                raise AssertionError(f"`{word}` never came; the command wrote {self.shown()!r}")

    def service(self, word):
        return SERVICE.replace("WORD", word).replace("PORT", str(self.port))

    def open(self, *words):
        for _ in range(ATTEMPTS):
            self.port = free_port()
            self.save(self.service("one"))
            self.start("run", "--watch", *words, str(self.file))
            try:
                return self.until_word("one")
            except AssertionError:
                if PORT_UNAVAILABLE not in self.shown():
                    raise
            self.end()                          # another process took the port first: another port
            self.seen["out"], self.read_to = b"", 0
        self.fail("no port was free")

    def busy(self):
        """A request that the service is answering, and that its stop waits for."""
        line = socket.create_connection(("127.0.0.1", self.port), timeout=LIMIT)
        line.sendall(b"GET /slow HTTP/1.1\r\nHost: localhost\r\n\r\n")
        self.until("slow began")
        return line

    def test_it_answers_through_a_fault_and_then_with_the_new_text(self):
        self.through_a_fault()

    @BUILT
    def test_the_vms_service_does_too(self):
        self.through_a_fault("--vm")

    def test_a_program_that_is_killed_waits_for_the_next_change(self):
        self.open()
        program, = [pid for pid, line in self.ours().items() if "watch.py" in line]
        os.kill(program, signal.SIGKILL)        # it is this test's
        self.until("the program ended with SIGKILL; the next change starts it again\n")
        self.save(self.service("two"))
        self.until_word("two")
        self.interrupt()
        self.assertEqual(self.waited(), 0)
        self.assert_none_left()

    def through_a_fault(self, *words):
        self.open(*words)
        self.save(self.service("two").replace("func word() String", "func word() Int"))
        self.until("check failed")
        self.until("the old program still runs\n")
        self.assertEqual(self.word(), "one")
        self.save(self.service("three"))
        self.until("; started again\n")
        self.until_word("three")
        self.save(self.service("four") + LONG)
        self.until_processes(3)                 # the watcher, the program and the check of the next one
        self.interrupt()
        self.assertEqual(self.waited(), 0)
        self.assert_none_left()
        with socket.socket() as s:
            self.assertNotEqual(s.connect_ex(("127.0.0.1", self.port)), 0)

    def test_a_program_that_does_not_stop_is_ended(self):
        self.open()
        with self.busy():
            self.save(self.service("two"))
            self.until("the old program did not stop in 3 s and was ended; started again\n")
            self.until_word("two")
        with self.busy():
            self.interrupt()
            self.until("Ctrl+C again ends it now\n")
            self.interrupt()
            self.assertEqual(self.waited(), 0)
        self.assert_none_left()

    def test_a_closed_terminal_ends_it(self):
        self.open()
        os.close(self.terminal)
        self.terminal, self.streams = None, {}
        self.assertEqual(self.waited(), -signal.SIGHUP)
        self.assert_none_left()


if __name__ == "__main__":
    unittest.main()
