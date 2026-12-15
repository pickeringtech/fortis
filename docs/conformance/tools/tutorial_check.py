"""A tutorial of the guide, done as a newcomer does it: each step in turn, in a new folder, with this checkout's own
`bin/fortis` in place of the downloaded one (X-1376).

  python3 -I conformance/tools/tutorial_check.py [--json] [--keep] [PAGE...]

The pages are docset_check.TUTORIALS (docs/guide/first-service.md). A tutorial marks a block with an HTML comment on the
line before it, which a reader never sees; docset_check.py leaves a marked block to this check.

- `<!-- tutorial: install -->`, a `sh` block: not run. Its lines must be the install lines of the documentation's
  front page (site.py's START). This checkout's `bin/` comes first on PATH instead.
- `<!-- tutorial: run -->`, a `sh` block: each line is a command, run in a terminal of its own (a pseudo-terminal, as
  a reader's window is), one after another, each to exit status 0. `cd DIR` changes the folder. The `text` block after
  it (only blank lines between) is what they print, together, each command's output ending in a newline as the next
  prompt does; without one, they must print nothing.
- `<!-- tutorial: start -->`, a `sh` block of one command: started in a terminal that it keeps, as in a second window,
  and waited for until it listens on its port. One runs at a time.
- `<!-- tutorial: output -->`, a `text` block: what the started program has printed since it started, or since the
  last such block, waited for.
- `<!-- tutorial: stop -->`, alone on its line: Ctrl+C to the started program, which must end with status 0. What it
  printed and no `output` block shows must be blank.
- `<!-- tutorial: FILE shows -->`: the block is lines of FILE as it now stands, whole lines, found once. This is how a
  tutorial quotes a file that `fortis new` wrote: a change to the starter that the page does not follow fails here, loudly.
- `<!-- tutorial: FILE becomes -->`: the lines that the last `shows` of FILE quoted are replaced by the block.
- `<!-- tutorial: FILE adds -->`: the block is put after those lines, with a blank line between.
  The changes are saved together before the next step that is not a change, as a reader edits a file and then saves it,
  so that a program that `--watch` runs starts again once for them.
- `<!-- tutorial: container -->`, a `sh` block: not run, as the gate has no Docker, and this check says so. Its commands
  must be the `docker` commands of the package's README, and the package must have its Dockerfile. showcase_check.py's
  row for `fortis new NAME --web` holds the package to the template and runs its tests and its native build, which are
  the Dockerfile's build stage, and tests/python/documentation/test_container_images.py holds the Dockerfile's images to
  this release's.

A FILE is relative to the folder that the commands have reached. The starter serves on port 8080: here a free port is
given in APP__PORT, and `8080` in a command, and in an `output` block, means that port; a program that finds it taken
by another process (D-1041) is started again on a fresh one, which the rest of the run uses. What is compared is the
terminal's text without its colours and carriage returns, with each line's trailing spaces and the last blank lines
dropped. Clock times `[HH:MM:SS]`, durations (`0.8 s`, `0.0004s`, `57 ms`) and request IDs (32 hexadecimal digits)
are compared as such, not by value. In a shown output, `…` stands for any text within its line, and a line of `…` alone
for any lines. At the end the package must be in the formatter's layout (`fortis fmt --check .`), since a reader copies
it. On Windows nothing runs: a terminal and `--watch` need Linux or macOS.

The report goes to `build/tutorial.json` (`--json`); `--keep` leaves the folder and says where it is.
"""
from __future__ import annotations

import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import docset_check as docset  # noqa: E402
sys.path.insert(0, os.path.join(ROOT, "tests", "python"))
from http_kit.test_backends import free_port, listening as held_by  # noqa: E402

BIN = os.path.join(ROOT, "bin")
STARTER_PORT = "8080"
COMMAND_S = 900          # a command's deadline: the first native build compiles the HTTP runtime, minutes on two cores
WAIT_S = 120             # how long a started program has to listen, or to print what a page shows
STOP_S = 30              # and to end after Ctrl+C
SIZE = (40, 160)         # the terminal's rows and columns
STEP = re.compile(r"(install|run|start|output|stop|container)|((?:[\w-][\w.-]*/)*[\w-][\w.-]*) (shows|becomes|adds)")
ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07]*\x07")
MASKS = ((re.compile(r"\[\d\d:\d\d:\d\d\]"), "[hh:mm:ss]"),
         (re.compile(r"(?<![\w.])\d+(?:\.\d+)? ?(?:ms|s)\b"), "<duration>"),
         (re.compile(r"\b[0-9a-f]{32}\b"), "<request id>"))
ANY = "…"
TAKEN = "runtime.port_unavailable"     # what a service says when another process took its port first (Platform 2.3)
ATTEMPTS = 3


# ---- the page ------------------------------------------------------------------------------------------------------

def steps(page, text):
    """(the page's steps in order, its problems). A step is {kind, line, lang, lines, file, shown}: `lines` the
    block's, `shown` the text of a `run` block's output block (None without one)."""
    lines = text.split("\n")
    blocks = docset.fences(text)
    at = {b["open"]: b for b in blocks}
    out, problems, owned = [], [], set()
    for i, line in enumerate(lines):
        m = docset.TUTORIAL_MARK.match(line)
        if not m:
            if "<!-- tutorial" in line:
                problems.append((i + 1, f"a tutorial marker stands alone on its line, `<!-- tutorial: STEP -->`: {line.strip()!r}"))
            continue
        words = m.group(1)
        s = STEP.fullmatch(words)
        if not s:
            problems.append((i + 1, f"`{words}` is no step: install, run, start, output, stop, container, or FILE shows|becomes|adds, "
                                    "where FILE is a path inside the folder that the commands have reached"))
            continue
        kind = s.group(1) or s.group(3)
        step = {"kind": kind, "line": i + 1, "file": s.group(2), "lines": [], "lang": None, "shown": None}
        block = at.get(i + 1)
        if kind == "stop":
            if block:
                problems.append((i + 1, "`stop` has no block: it is Ctrl+C in the started program's terminal"))
                continue
            out.append(step)
            continue
        if not block:
            problems.append((i + 1, f"the `{words}` marker must stand on the line before its block"))
            continue
        if block["bad"]:
            continue                                       # docset_check reports a malformed fence
        step.update(line=block["start"] + 1, lines=block["lines"], lang=block["lang"])
        owned.add(block["open"])
        want = {"install": "sh", "run": "sh", "start": "sh", "container": "sh", "output": "text"}.get(kind)
        if want and block["lang"] != want:
            problems.append((step["line"], f"a `{kind}` block is a `{want}` block, not `{block['lang'] or 'plain'}`"))
            continue
        if kind == "start" and len([c for c in block["lines"] if c.strip()]) != 1:
            problems.append((step["line"], "a `start` block holds one command"))
            continue
        after = block.get("next")
        if kind == "run" and after and after["lang"] == "text" and not marked(lines, after):
            step["shown"] = after["lines"]
            owned.add(after["open"])
        out.append(step)
    for b in blocks:
        if b["lang"] in ("sh", "text") and b["open"] not in owned and not b["bad"]:
            problems.append((b["start"], f"a `{b['lang']}` block that is no step of the tutorial: mark it, so that it is run"))
    return out, problems


def marked(lines, block):
    """Whether a marker stands on the line before a block."""
    return block["open"] > 0 and docset.TUTORIAL_MARK.match(lines[block["open"] - 1]) is not None


# ---- what a terminal shows -----------------------------------------------------------------------------------------

def plain(text):
    """The text a terminal shows, without colours and carriage returns, each line without its trailing spaces and
    without the blank lines at the end; every line ends in a newline."""
    text = ANSI.sub("", text).replace("\r\n", "\n").replace("\r", "")
    lines = [line.rstrip() for line in text.split("\n")]
    while lines and not lines[-1]:
        lines.pop()
    return "".join(line + "\n" for line in lines)


def masked(text):
    for pattern, word in MASKS:
        text = pattern.sub(word, text)
    return text


def pattern(shown_lines, port=None):
    """A regular expression for what a page shows: `…` is any text in its line, a line of `…` any lines."""
    parts = []
    for line in plain("\n".join(shown_lines)).split("\n")[:-1]:
        if port is not None:
            line = re.sub(rf"\b{STARTER_PORT}\b", str(port), line)
        if line.strip() == ANY:
            parts.append(r"(?:[^\n]*\n)*?")
        else:
            parts.append(r"[^\n]*?".join(re.escape(masked(piece)) for piece in line.split(ANY)) + r"\n")
    return re.compile("".join(parts))


def agrees(shown_lines, actual, port=None):
    return pattern(shown_lines, port).fullmatch(masked(plain(actual))) is not None


# ---- a terminal of its own -----------------------------------------------------------------------------------------

# A shell gives the command that it runs in the foreground Ctrl+C and Ctrl+\ as they are, whatever it was given. A check
# that a shell started in the background, or under nohup, has them ignored, and a command would keep that (a watcher
# that `fortis run --watch` starts keeps an ignored Ctrl+C ignored, as nohup asks): so each command is started by this,
# which puts them back and becomes the shell.
FOREGROUND = ("import os, signal, sys; [signal.signal(s, signal.SIG_DFL) for s in (signal.SIGINT, signal.SIGQUIT)]; "
              "os.execv('/bin/sh', ['/bin/sh', '-c', sys.argv[1]])")


class Terminal:
    """A command in a pseudo-terminal of its own, as in a reader's window, leading a process group of its own, so that
    Ctrl+C reaches it and what it starts; what it prints is read as it prints it, so it never waits on a full terminal."""

    def __init__(self, command, cwd, env):
        import fcntl
        import pty
        import struct
        import termios
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", SIZE[0], SIZE[1], 0, 0))
        try:
            self.proc = subprocess.Popen([sys.executable, "-I", "-c", FOREGROUND, command], cwd=cwd, env=env, stdin=slave, stdout=slave,
                                         stderr=slave, start_new_session=True, close_fds=True)
        finally:
            os.close(slave)
        self.master, self.data, self.lock, self.closed = master, bytearray(), threading.Lock(), threading.Event()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        while True:
            try:
                chunk = os.read(self.master, 65536)
            except OSError:                                # EIO on Linux once every writer has closed the terminal
                chunk = b""
            if not chunk:
                self.closed.set()
                return
            with self.lock:
                self.data += chunk

    def text(self, since=0):
        return self.since(since)[0]

    def since(self, start):
        """(what it has printed from byte `start` on, the byte it has printed up to), taken at one moment."""
        with self.lock:
            return bytes(self.data[start:]).decode("utf-8", "replace"), len(self.data)

    def interrupt(self):
        """Ctrl+C: SIGINT to the terminal's foreground process group, which this command leads."""
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGINT)

    def finish(self, seconds):
        """The exit status once the command ends, within `seconds`; None after it is ended for taking longer."""
        try:
            code = self.proc.wait(timeout=seconds)
        except subprocess.TimeoutExpired:
            code = None
        self.closed.wait(2)                                # what it printed last, unless a process it left holds the terminal
        return code

    def close(self):
        """End the command and every process below it that it has not ended (a program that a watcher started leads a
        session of its own), each by its process ID and the time it started, so that no other process is reached, then
        close the terminal."""
        family = below(self.proc.pid) if self.proc.poll() is None else []
        if self.proc.poll() is None:
            self.interrupt()
            try:
                self.proc.wait(timeout=STOP_S)
            except subprocess.TimeoutExpired:
                pass
        for pid, began in reversed(family):
            if began is not None and started_at(pid) == began:
                try:
                    os.kill(pid, signal.SIGKILL)
                except OSError:
                    pass
        if self.proc.poll() is None:
            try:
                os.killpg(self.proc.pid, signal.SIGKILL)
            except OSError:
                pass
            self.proc.wait()
        try:
            os.close(self.master)
        except OSError:
            pass


def below(pid):
    """[(process ID, the time it started)] of `pid` and the processes below it, as Linux's /proc says; none elsewhere,
    where the process group alone is ended."""
    from http_kit.test_backends import _family
    return [(p, started_at(p)) for p in _family(pid)] if os.path.isdir("/proc/self") else []


def started_at(pid):
    """When process `pid` started, in clock ticks since boot (/proc/PID/stat's 22nd field), or None."""
    try:
        with open(f"/proc/{pid}/stat", encoding="ascii", errors="replace") as f:
            return f.read().rsplit(")", 1)[1].split()[19]
    except (OSError, IndexError):
        return None


def listens(program, port, seconds):
    """Whether the started program, or a process below it, listens on `port` within `seconds`."""
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        held = held_by(program.proc.pid, port)
        if held is None:                                   # a system that cannot say whose it is: any listener
            import socket
            try:
                socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
                held = True
            except OSError:
                held = False
        if held:
            return True
        if program.proc.poll() is not None or TAKEN in program.text():
            return False
        time.sleep(0.05)
    return False


# ---- the steps -----------------------------------------------------------------------------------------------------

class Tutorial:
    """The state of one run through a page: its folder, the folder the commands have reached, the started program and
    the place of each file that a `shows` quoted."""

    def __init__(self, folder, port):
        self.folder, self.cwd, self.port = folder, folder, port
        self.program, self.seen, self.places, self.unsaved = None, 0, {}, {}
        self.env = {k: v for k, v in os.environ.items() if not k.startswith("APP__") and k not in ("FORTIS_STAGE", "FORTIS_TELEMETRY", "NO_COLOR")}
        self.env.update(PATH=BIN + os.pathsep + os.environ.get("PATH", ""), TERM="xterm-256color", APP__PORT=str(port))

    def command(self, words):
        return re.sub(rf"\b{STARTER_PORT}\b", str(self.port), words)

    def do(self, step):
        """None when the step holds, else what went wrong."""
        if step["kind"] not in ("shows", "becomes", "adds"):
            self.save()
        return getattr(self, "step_" + step["kind"])(step)

    def save(self):
        """Save every file that a change has changed since the last save."""
        for path, lines in self.unsaved.items():
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write("\n".join(lines))
        self.unsaved = {}

    def lines(self, path):
        return self.unsaved[path] if path in self.unsaved else read(path)

    def step_install(self, step):
        install = load_site().START.split("\n")[:2]
        if [line for line in step["lines"] if line.strip()] != install:
            return f"the install lines are not the front page's (site.py START): {install}"
        return None

    def step_run(self, step):
        said = []
        for line in step["lines"]:
            words = line.strip()
            if not words or words.startswith("#"):
                continue
            parts = shlex.split(words, comments=True)
            if parts[0] == "cd":
                there = os.path.normpath(os.path.join(self.cwd, *parts[1:]))
                if len(parts) != 2 or not os.path.isdir(there) or not there.startswith(self.folder):
                    return f"`{words}`: no such folder in the tutorial's"
                self.cwd = there
                continue
            if self.program is not None and self.program.proc.poll() is None and not listens(self.program, self.port, WAIT_S):
                return f"`{words}`: the started program does not listen on its port; it printed {tail(self.program.text(self.seen))}"
            terminal = Terminal(self.command(words), self.cwd, self.env)
            try:
                code = terminal.finish(COMMAND_S)
                text = terminal.text()
            finally:
                terminal.close()
            if code != 0:
                return f"`{words}` ended with {'no status in ' + str(COMMAND_S) + ' s' if code is None else 'status ' + str(code)}: {tail(text)}"
            said.append(plain(text))
        shown = step["shown"] or []
        if not agrees(shown, "".join(said)):
            return f"what the commands print differs from what the page shows:\n  shown:  {masked(plain(chr(10).join(shown)))!r}\n  actual: {masked(''.join(said))!r}"
        return None

    def step_start(self, step):
        if self.program is not None:
            if self.program.proc.poll() is None:
                return "a program started before is still running: stop it first"
            left = self.unshown()
            if left:
                return left
        words = next(line.strip() for line in step["lines"] if line.strip())
        for attempt in range(ATTEMPTS):
            # `exec`: the shell becomes the program, so that Ctrl+C and its exit status are the program's own
            self.program, self.seen = Terminal("exec " + self.command(words), self.cwd, self.env), 0
            if listens(self.program, self.port, WAIT_S):
                return None
            if TAKEN not in self.program.text() or attempt == ATTEMPTS - 1:
                return f"`{words}` did not listen on its port in {WAIT_S} s; it printed {tail(self.program.text())}"
            # another process took the port after it was drawn (D-1041): the rest of the tutorial uses a fresh one
            self.program.close()
            self.port = free_port()
            self.env["APP__PORT"] = str(self.port)
        return None

    def step_output(self, step):
        if self.program is None:
            return "an `output` block, and no program has been started"
        deadline = time.monotonic() + WAIT_S
        while True:
            ended = self.program.closed.is_set()
            text, end = self.program.since(self.seen)
            if agrees(step["lines"], text, self.port):
                self.seen = end
                return None
            if time.monotonic() > deadline or ended:
                return (f"what the started program printed differs from what the page shows:\n  shown:  "
                        f"{masked(plain(chr(10).join(step['lines'])))!r}\n  actual: {masked(plain(text))!r}")
            time.sleep(0.1)

    def step_stop(self, step):
        if self.program is None or self.program.proc.poll() is not None:
            return "Ctrl+C, and no program is running"
        self.program.interrupt()
        code = self.program.finish(STOP_S)
        if code != 0:
            return (f"after Ctrl+C the program ended with {'no status in ' + str(STOP_S) + ' s' if code is None else 'status ' + str(code)}; "
                    f"it printed {tail(self.program.text(self.seen))}")
        return None

    def unshown(self):
        """What the last started program printed that no `output` block showed, which must be blank; and it is closed."""
        program, self.program = self.program, None
        program.finish(0.1)
        text = program.text(self.seen)
        program.close()
        return f"the program printed what the page does not show: {tail(text)}" if plain(text) else None

    def path(self, step):
        return os.path.join(self.cwd, *step["file"].split("/"))

    def step_shows(self, step):
        path = self.path(step)
        if not os.path.isfile(path):
            return f"{step['file']} is not in the folder"
        have = self.lines(path)
        found = [i for i in range(len(have) - len(step["lines"]) + 1) if have[i:i + len(step["lines"])] == step["lines"]]
        if len(found) != 1:
            return (f"the page quotes {len(step['lines'])} lines of {step['file']} that are " +
                    ("not in it as it now stands" if not found else f"in it {len(found)} times") + f": {step['lines'][:2]}")
        self.places[path] = (found[0], found[0] + len(step["lines"]))
        return None

    def step_becomes(self, step):
        return self.edit(step, lambda have, a, b: (have[:a] + step["lines"] + have[b:], a, a + len(step["lines"])))

    def step_adds(self, step):
        return self.edit(step, lambda have, a, b: (have[:b] + [""] + step["lines"] + have[b:], b + 1, b + 1 + len(step["lines"])))

    def edit(self, step, change):
        path = self.path(step)
        if path not in self.places:
            return f"`{step['kind']}` of {step['file']}, which no `shows` has quoted since it was last changed"
        have, (a, b) = self.lines(path), self.places.pop(path)
        self.unsaved[path], a, b = change(have, a, b)
        return None

    def step_container(self, step):
        readme = os.path.join(self.cwd, "README.md")
        if not os.path.isfile(os.path.join(self.cwd, "Dockerfile")) or not os.path.isfile(readme):
            return "the package has no Dockerfile, or no README that says how to use it"
        with open(readme, encoding="utf-8") as f:
            text = f.read()
        given = [line.strip() for b in docset.fences(text) if b["lang"] == "sh"
                 for line in b["lines"] if line.strip().startswith("docker ")]
        mine = [line.strip() for line in step["lines"] if line.strip()]
        if mine != given:
            return f"the container's commands are not the package README's: {given}"
        return None


def read(path):
    with open(path, encoding="utf-8", newline="") as f:
        return f.read().split("\n")


def tail(text, n=600):
    return repr(docset.rooted(plain(text))[-n:])


_SITE = []


def load_site():
    """conformance/tools/site.py, by its path: `site` is also the name of Python's own module."""
    if not _SITE:
        import importlib.util
        spec = importlib.util.spec_from_file_location("fortis_docs_site", os.path.join(HERE, "site.py"))
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        _SITE.append(module)
    return _SITE[0]


NOT_RUN = ("container", "not run: the gate has no Docker. showcase_check.py's row for `fortis new NAME --web` runs the "
           "package's tests and native build, the Dockerfile's build stage, and test_container_images.py holds its images to this release")


def judge(page, keep=False):
    """A docset-style row for one tutorial: a check for each step, in order, to the first that fails."""
    row = {"id": page, "page": page, "line": 1, "verdict": "accept", "backends": {}}
    with open(os.path.join(ROOT, page), encoding="utf-8") as f:
        found, problems = steps(page, f.read())
    checks = [("docs", f"line {line}: well-formed", False, why) for line, why in problems]
    if not found:
        checks.append(("docs", "the page has steps", False, "no `<!-- tutorial: … -->` marker"))
    if checks:
        return docset.finish(row, checks)
    if os.name != "posix":
        return docset.finish(row, [("tutorial", "not run on Windows: a terminal and `--watch` need Linux or macOS", True, "")])
    if shutil.which("curl") is None:
        return docset.finish(row, [("tutorial", "curl is installed, as the tutorial's calls need it", False, "no curl on PATH")])
    folder = os.path.realpath(tempfile.mkdtemp(prefix="fortis-tutorial-"))
    tutorial = Tutorial(folder, free_port())
    try:
        for step in found:
            what = f"line {step['line']}: {step['kind']}" + (f" {step['file']}" if step["file"] else "")
            if step["kind"] == "container":
                why = tutorial.do(step)
                checks.append(("tutorial", what + ": the package's own commands, and its Dockerfile", why is None, why or ""))
                checks.append(("tutorial", what + ": " + NOT_RUN[1], True, ""))
            else:
                started = time.monotonic()
                try:
                    why = tutorial.do(step)
                except OSError as error:                   # no terminal to be had, a file that cannot be written
                    why = f"{type(error).__name__}: {error}"
                checks.append(("tutorial", what, why is None, why or f"{time.monotonic() - started:.1f} s"))
            if why:
                break
        else:
            tutorial.save()
            running = tutorial.program is not None and tutorial.program.proc.poll() is None
            checks.append(("tutorial", "the page stops every program that it starts", not running, "a started program still runs at the end" if running else ""))
            left = tutorial.unshown() if tutorial.program is not None else None
            checks.append(("tutorial", "the last program printed nothing that the page does not show", left is None, left or ""))
            if os.path.isfile(os.path.join(tutorial.cwd, "project.yaml")):
                fmt = Terminal("fortis fmt --check .", tutorial.cwd, tutorial.env)
                code = fmt.finish(COMMAND_S)
                checks.append(("tutorial", "the package is in the formatter's layout", code == 0, tail(fmt.text())))
                fmt.close()
    finally:
        if tutorial.program is not None:
            tutorial.program.close()
        if keep:
            print(f"tutorial: the folder is kept at {folder}")
        else:
            shutil.rmtree(folder, ignore_errors=True)
    return docset.finish(row, checks)


def main(argv):
    pages = [a for a in argv if not a.startswith("-")] or list(docset.TUTORIALS)
    rows = []
    for page in pages:
        started = time.monotonic()
        row = judge(page, keep="--keep" in argv)
        rows.append(row)
        print(f"{'PASS' if row['ok'] else 'FAIL'} {page} ({time.monotonic() - started:.0f} s)")
        for c in row["checks"]:
            if not c["ok"] or "-v" in argv or c["check"].endswith(NOT_RUN[1]):
                print(f"  {'ok' if c['ok'] else 'NO'} {c['check']}" + (f": {c['detail']}" if not c["ok"] else ""))
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        with open(os.path.join(ROOT, "build", "tutorial.json"), "w", encoding="utf-8", newline="") as f:
            json.dump({"pages": pages, "rows": rows}, f, indent=1)
    ok = all(r["ok"] for r in rows)
    print(f"tutorial check: {'OK' if ok else 'FAILED'} ({len(rows)} page{'s' if len(rows) != 1 else ''})")
    return 0 if ok else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
