"""`fortis check|test|run --watch`: the command again at each save (X-1370).

Each round is the plain command, run as a child, so it gives what the command gives without `--watch`, in the same form
and on the same streams. This module decides when, and what becomes of the processes. One round is made otherwise, where
it can be (`Watcher.from_daemon`): `check --watch DIR`, with no other option, asks the daemon (compiler/query-db), which
keeps the package's check in memory and works out only what a change reaches. Its records are the same bytes; where it
cannot answer, the plain command does.

**What is watched** (`Inputs`): what the command reads. For a package: its project.yaml and fortis.lock, its sources,
its tests (unless the command is `run`), the snapshots of its tests (`test`), and the same of each package it depends
on; for a file outside any package, the file. Build output is none of these, so a round never starts the next.

**When** (`Watcher.settled`): the files are looked at a few times a second, and compared by their contents, so that
saving a file without changing it does nothing. Editors save in several steps, so a change is taken once nothing has moved for
QUIET_S. What a round was given is noted before it starts: a change during it differs from that and gives the next one.

**A program** (`run`) starts in two steps. The new text's child checks it, and says on its standard input, a socket,
that it is ready (`hold`, or fortisc's `--held`). Until then the old program runs on, also when the new text has a
fault. Then the old one is asked to stop with SIGTERM, as an operator asks a service (Platform 2.3), is ended after
STOP_S, and only then is the new one told to start, so that its port is free. Its standard input is at its end.

**Processes** (`Child`): each child leads a session of its own, so it and what it starts are signalled as one group,
and the terminal's Ctrl+C reaches only the watcher, which ends them. A group is signalled only while its leader is not
yet reaped: until then no other process can have its number."""
import hashlib
import json
import os
import select
import signal
import socket
import stat
import subprocess
import sys
import time

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.realpath(__file__)), "..", ".."))
sys.path.insert(0, os.path.join(ROOT, "conformance", "tools"))
import characters       # noqa: E402
import package_lock     # noqa: E402
import project          # noqa: E402
import record_colour    # noqa: E402

COMMAND = os.path.join(ROOT, "bin", "fortis")
DAEMON = os.path.join(ROOT, "compiler", "target", "release", "fortisd")
LOOK_S = 0.25            # how often the files are looked at
REST = 20                # and how many times what a look took passes before the next, so it takes 5% of one core at most,
REST_S = 2.0             # up to this long: a disk that was slow once does not hide the next save
QUIET_S = 0.1            # how long nothing must move before a change is taken
RESTLESS_S = 2.0         # files that never stop moving are taken as they are after this long
STOP_S = 3.0             # how long a program that is asked to stop has, before it is ended
SOON_S = 0.5             # how long of that passes in silence when the watcher ends
FRESH_S = 2.0            # a file this new can change again without a change of its times or size: its contents are read
READY = b"ready\n"
WHY_NOT = {
    "--update-snapshots": "it would write the snapshots at each save, with no look at them between",
    "--mutants": "it tests many changed copies of the program, which takes far longer than a save",
    "--inventory": "its record is for a program that is run once",
}


# ---- the program's side --------------------------------------------------------------------------------------------

def hold():
    """In a round's child, once the program is checked and about to run: say so, and wait to be told to start. A child
    whose watcher has gone does not start."""
    for stream in (sys.stdout, sys.stderr):
        stream.flush()
    try:
        os.write(0, READY)
        told = os.read(0, 1)
    except OSError:
        told = b""
    if not told:
        sys.exit(1)


# ---- what is watched -----------------------------------------------------------------------------------------------

class Inputs:
    """The files that a command reads, found again at each look, so that new, deleted and renamed files count."""

    def __init__(self, cmd, targets, enclosing, tests=True):
        self.cmd, self.targets, self.enclosing, self.tests = cmd, targets, enclosing, tests
        self.homes = {}                     # {target: the directory of its package, or None}, found again at each change
        self.known = {}                     # {path: (its stat signature, the digest of its contents)}
        self.depends = {}                   # {(a manifest's path, its digest): what it depends on}

    def look(self):
        """{path: the digest of its contents} of every watched file there is now."""
        self.now, self.kept, self.walked = {}, {}, set()
        for target in self.targets:
            if target not in self.homes:
                self.homes[target] = target if os.path.isdir(target) else (self.enclosing(target) or (None,))[0]
            directory = self.homes[target]
            if directory is None:
                self.add(target)
                if self.cmd == "test":
                    folder, stem = os.path.split(target)
                    self.snapshots(os.path.join(folder, "snapshots"), os.path.splitext(stem)[0] + ".")
            else:
                self.package(project.absolute_path(directory))
        self.known = self.kept
        return self.now

    def package(self, root):
        """A package and those it depends on, found as resolve.load_graph finds them."""
        if root in self.walked:
            return
        self.walked.add(root)
        self.add(os.path.join(root, "fortis.lock"))
        if self.cmd == "test":
            self.snapshots(os.path.join(root, "tests", "snapshots"))
        search, todo, done = project.search_dir(root), [root], set()
        while todo:
            directory = todo.pop()
            if directory in done:
                continue
            done.add(directory)
            manifest = os.path.join(directory, "project.yaml")
            self.add(manifest)
            for rel, path in project.layout(directory)[0].items():
                if self.tests or rel.startswith("src/"):
                    self.add(path)
            for name, version in self.dependencies(manifest):
                # the standard package is the toolchain's own, whatever folder of its name lies beside the package
                found = None if package_lock.is_standard(name) else project.find_package_dir(search, name, version)
                if found is not None:
                    todo.append(found)

    def dependencies(self, manifest):
        """The packages a manifest names; none while it cannot be read, as then nothing but it decides the round."""
        key = (manifest, self.now.get(manifest))
        if key not in self.depends:
            try:
                self.depends = {k: v for k, v in self.depends.items() if k[0] != manifest}
                self.depends[key] = list(project.read_manifest(manifest)["dependencies"].items())
            except (project.ManifestError, OSError):
                self.depends[key] = []
        return self.depends[key]

    def snapshots(self, directory, prefix=""):
        try:
            names = os.listdir(directory)
        except OSError:
            return
        for name in names:
            if name.endswith(".txt") and name.startswith(prefix):
                self.add(os.path.join(directory, name))

    def add(self, path):
        """Note a file by its contents, which are read again only when its stat differs or the file is fresh."""
        if path in self.now:
            return
        try:
            st = os.stat(path)
            signature = (st.st_dev, st.st_ino, st.st_mode, st.st_size, st.st_mtime_ns, st.st_ctime_ns)
            held, digest = self.known.get(path, (None, None))
            if held != signature:
                digest = "not a file"                      # never opened: a FIFO would wait for its writer
                if stat.S_ISREG(st.st_mode):
                    with open(path, "rb") as stream:
                        digest = hashlib.sha256(stream.read()).hexdigest()
            fresh = min(abs(time.time() - st.st_mtime), abs(time.time() - st.st_ctime)) < FRESH_S
            self.kept[path] = (None if fresh else signature, digest)
        except FileNotFoundError:
            return
        except OSError:
            digest = "unreadable"
        self.now[path] = digest


def difference(old, new):
    """What changed between two looks, in words: one file by its name, then how many more there are."""
    changed = sorted((p, "changed" if p in old and p in new else "added" if p in new else "removed")
                     for p in old.keys() | new.keys() if old.get(p) != new.get(p))
    # a rename removes one file and adds another: the new name says more
    changed.sort(key=lambda c: c[1] == "removed")
    path, what = changed[0]
    more = len(changed) - 1
    return f"{shown(path)} {what}" + (f" and {more} more file{'s' if more > 1 else ''}" if more else "")


def shown(path):
    """A file as the reader knows it, from here, with any character that cannot be seen written out (D-2035)."""
    relative = os.path.relpath(path)
    return characters.visible(path if relative.startswith(os.pardir) else relative)


# ---- processes -----------------------------------------------------------------------------------------------------

class Child:
    """A process that leads a session, and so a process group, of its own. It is reaped only by `finish`, after its
    group's last signal: while it is not reaped, its number, which is the group's, cannot be given to another."""

    def __init__(self, argv, held=False, daemon=False):
        self.line, held = None, held or daemon             # our end of its standard input, and of a daemon's output too
        theirs = subprocess.DEVNULL
        if held:
            self.line, theirs = socket.socketpair()
        streams = {"stdout": theirs, "stderr": subprocess.DEVNULL} if daemon else {}
        try:
            self.process = subprocess.Popen(argv, stdin=theirs, start_new_session=True, **streams)
        finally:
            if held:
                theirs.close()
        self.pid, self.status, self.gone, self.queue = self.process.pid, None, False, None
        if not hasattr(os, "waitid"):                      # macOS before Python 3.13: the kernel's queue says so instead
            try:
                self.queue = select.kqueue()
                self.queue.control([select.kevent(self.pid, select.KQ_FILTER_PROC, select.KQ_EV_ADD, select.KQ_NOTE_EXIT)], 0)
            except ProcessLookupError:
                self.gone = True                           # it has ended already

    def ended(self):
        """Whether the child itself has ended, without reaping it."""
        if not self.gone:
            if self.queue is not None:
                self.gone = bool(self.queue.control(None, 1, 0))
            else:
                self.gone = os.waitid(os.P_PID, self.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is not None
        return self.gone

    def signal(self, signum):
        """Signal the child's group. Only a child that is not reaped has one that is surely its own."""
        if self.status is None:
            try:
                os.killpg(self.pid, signum)
            except (ProcessLookupError, PermissionError):  # macOS refuses a group whose processes have all ended
                pass

    def finish(self):
        """End whatever is left of the group, and take the child's status (negative: the signal that ended it)."""
        if self.status is None:
            self.signal(signal.SIGKILL)
            self.status = self.process.wait()
            for held in (self.line, self.queue):
                if held is not None:
                    held.close()
        return self.status


class Watcher:
    def __init__(self, cmd, words, inputs, speak, colour, package=None, render=None):
        self.cmd, self.words, self.inputs, self.speak, self.colour = cmd, words, inputs, speak, colour
        self.program = None                                # the program that runs now (`run`)
        self.child = None                                  # the round's child
        self.package, self.render = package, render        # the one package that the daemon may check; a record's text
        self.daemon = self.anchor = None                   # the daemon, and the module that each request gives it
        self.stops = []                                    # the signals that asked the watcher to end
        self.given = {}

    # ---- waiting

    def __enter__(self):
        """Take the signals. They only leave a note and wake `pause`, so none can come between a child's start and the
        line that remembers it. One that this process was started to ignore (`nohup`) stays ignored."""
        self.wakes, waker = os.pipe()
        self.waker = waker
        for fd in (self.wakes, waker):
            os.set_blocking(fd, False)
        self.before = {}
        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGQUIT, signal.SIGCHLD):
            if signum == signal.SIGCHLD or signal.getsignal(signum) is not signal.SIG_IGN:
                self.before[signum] = signal.signal(signum, lambda s, _: self.stops.append(s) if s != signal.SIGCHLD else None)
        self.before_waker = signal.set_wakeup_fd(waker, warn_on_full_buffer=False)
        return self

    def __exit__(self, *_):
        """However the watcher ends, no process that it started is left."""
        children = [c for c in (self.child, self.program, self.daemon) if c is not None]
        for child in children:
            child.signal(signal.SIGTERM)
        if not self.until_ended(children, min(SOON_S, STOP_S)):
            self.write([("quiet", f"waiting {STOP_S:g} s at most for the program to stop; Ctrl+C again ends it now")])
            self.until_ended(children, STOP_S - SOON_S)
        for child in children:
            child.finish()
        signal.set_wakeup_fd(self.before_waker)
        for signum, handler in self.before.items():
            signal.signal(signum, signal.SIG_DFL if handler is None else handler)
        os.close(self.wakes)
        os.close(self.waker)

    def pause(self, seconds, *also):
        """Wait that long at most: a signal, the end of a child or something to read on `also` ends it."""
        ready, _, _ = select.select([self.wakes, *also], [], [], max(0, seconds))
        if self.wakes in ready:
            try:
                os.read(self.wakes, 4096)
            except BlockingIOError:
                pass

    def until_ended(self, children, seconds):
        """Give the children, asked to stop, that long for it; a second Ctrl+C gives them no more. Whether all did."""
        deadline = time.monotonic() + seconds
        while not all([c.ended() for c in children]):
            if time.monotonic() >= deadline or self.stops.count(signal.SIGINT) > 1:
                return False
            self.pause(min(LOOK_S, deadline - time.monotonic()))
        return True

    def settled(self):
        """Wait for a change of the watched files and then for quiet: what they hold, or None when asked to end. The
        program's own end is noted on the way."""
        while not self.stops:
            looked = time.monotonic()
            now = self.inputs.look()
            if now == self.given:
                self.pause(max(LOOK_S, min(REST_S, REST * (time.monotonic() - looked))))
                self.note_end()
                if unread():
                    return None
                continue
            self.inputs.homes.clear()
            since, latest = time.monotonic(), time.monotonic() + RESTLESS_S
            while not self.stops and time.monotonic() - since < QUIET_S and time.monotonic() < latest:
                self.pause(QUIET_S / 4)
                moved = self.inputs.look()
                if moved != now:
                    now, since = moved, time.monotonic()
            if now != self.given:                          # a burst can end where it began
                return now
        return None

    # ---- rounds

    def watch(self):
        """Round after round until asked to end; the exit status."""
        why, self.given = None, self.inputs.look()
        while True:
            status = self.start_again(why) if self.cmd == "run" else self.run_again(why)
            if status is not None and not self.stops:
                return status
            found = self.settled()
            if found is None:
                return 0
            why, self.given = difference(self.given, found), found

    def run_again(self, why):
        """One round of `check` or `test`."""
        began = time.monotonic()
        records = self.from_daemon() if self.package is not None else None
        if records is not None:
            status = self.give(records)
        else:
            if self.stops:
                return None
            self.child = Child(command(self.words))
            while not self.child.ended():
                if self.stops:
                    return None
                self.pause(LOOK_S)
            status, self.child = self.child.finish(), None
        if why is None and status == 2:
            return status                                  # the command's words are wrong: no save makes them right
        what = "tests" if self.cmd == "test" else "check"
        self.say(why, (what, "pass", "passed") if status == 0 else (what, "error", "failed" if status == 1 else f"ended with {named(status)}"), began)
        return None

    def from_daemon(self):
        """The records of the package as it is on disk now, as JSON lines, or None when the daemon cannot give them. It
        reads the files again before each answer, so one request makes a round: a module with the text that it has on
        disk. That text stays with the daemon, so each round gives the same module, its anchor, and no other."""
        request = {"op": "open"}
        if self.daemon is not None:
            try:
                with open(os.path.join(self.package, self.anchor), encoding="utf-8", newline="") as stream:
                    request = {"op": "edit", "file": self.anchor, "text": stream.read()}
            except (OSError, ValueError):
                self.dismiss()                             # the anchor has gone, or is no text: start from nothing
        if self.daemon is None:
            self.daemon = Child([DAEMON, project.absolute_path(self.package)], daemon=True)
        reply = self.answer(request)
        if self.stops:
            return None
        records = reply.get("records") if reply.get("ok") is True else None
        if request["op"] == "open":
            self.anchor = next((m for m in reply.get("modules", []) if not m.startswith("..")), None)
            if records is None:
                self.package = None                        # a package outside its scope: the plain command from now on
        if records is None or self.anchor is None:
            self.dismiss()
        return records

    def answer(self, request):
        """The daemon's reply to one request; an empty one when it ends or says what is no reply."""
        line, data, reply = self.daemon.line, json.dumps(request).encode() + b"\n", b""
        while not self.stops and not reply.endswith(b"\n"):
            try:
                data = data[line.send(data, socket.MSG_DONTWAIT):] if data else data
            except BlockingIOError:
                pass
            except OSError:
                return {}
            self.pause(0.01 if data else LOOK_S, line)
            try:
                part = line.recv(1 << 16, socket.MSG_DONTWAIT)
            except BlockingIOError:
                continue
            except OSError:
                return {}
            if not part:
                return {}
            reply += part
        try:
            return json.loads(reply)
        except ValueError:
            return {}

    def dismiss(self):
        self.daemon.finish()
        self.daemon = None

    def give(self, records):
        """Write a round's records as `fortis check DIR` writes them, and give its status."""
        found = [json.loads(record) for record in records]
        as_json = self.words[2] == "json" if self.words[1] == "--format" else not os.isatty(1)
        lines = records if as_json else [self.render(record) for record in found]
        if not lines and not as_json:
            lines = [f"{self.package}: no findings ({sum(path.endswith('.ft') for path in self.given)} modules)"]
        data = "".join(line + "\n" for line in lines).encode("utf-8", errors="backslashreplace")
        while data and not self.stops:
            # only as much as a pipe surely takes, and once it does: a reader that waits does not hold up Ctrl+C
            _, ready, _ = select.select([self.wakes], [1], [], LOOK_S)
            try:
                data = data[os.write(1, data[:512]):] if ready else data
            except OSError:
                break                                      # nobody reads it: `unread` ends the watcher
            self.pause(0)
        return 1 if any(record["severity"] == "error" for record in found) else 0

    def start_again(self, why):
        """One round of `run`: check the new text beside the old program, then put the new program in its place."""
        began = time.monotonic()
        self.child = child = Child(command(self.words, held=True), held=True)
        heard = b""
        while heard != READY and not child.ended():
            if self.stops:
                return None
            self.pause(LOOK_S, child.line)
            self.note_end()
            heard += heard_from(child.line)
        if heard != READY:
            status, self.child = child.finish(), None
            if why is None and status in (2, 3):
                return status                              # wrong words, or the tools that it needs are not built
            self.say(why, ("check", "error", "failed"), began, "the old program still runs" if self.program else "nothing runs")
            return None
        self.note_end()
        note = "started"
        if self.program is not None:
            old, note = self.program, "started again"
            old.signal(signal.SIGTERM)
            if not self.until_ended([old], STOP_S) and not self.stops:
                note = f"the old program did not stop in {STOP_S:g} s and was ended; started again"
            old.finish()
            self.program = None
        if self.stops:
            return None
        self.say(why, ("check", "pass", "passed"), began, note)
        try:
            child.line.sendall(b"\n")                      # start
            child.line.shutdown(socket.SHUT_RDWR)          # and its standard input is at its end
        except OSError:
            pass                                           # it has ended since: noted as any program's end is
        self.program, self.child = child, None
        return None

    def note_end(self):
        """A program that ended by itself is reported once, and starts again with the next change, never by itself."""
        if self.program is not None and self.program.ended():
            status, self.program = self.program.finish(), None
            self.write([("quiet", stamp()), ("pass" if status == 0 else "error", f"the program ended with {named(status)}"),
                        ("quiet", "; the next change starts it again")])

    # ---- what the reader sees

    def say(self, why, result, began, then=None):
        """A round's one line: what changed, the result and the time that it took."""
        what, part, word = result
        self.write([("quiet", stamp() + (f"{why}: " if why else "") + what + " "), (part, word),
                    ("quiet", f" in {time.monotonic() - began:.1f} s" + (f"; {then}" if then else "")
                     + ("" if why else f"; watching {len(self.given)} file{'s' if len(self.given) != 1 else ''}, Ctrl+C ends it"))])

    def write(self, parts):
        """To standard error, as text, where the command's own records there are text; nothing beside JSON lines."""
        if not self.speak:
            return
        text = "".join(f"\x1b[{record_colour.ANSI[part]}m{piece}\x1b[0m" if self.colour else piece for part, piece in parts)
        try:
            sys.stderr.write(text + "\n")
            sys.stderr.flush()
        except (OSError, ValueError):
            pass                                           # the terminal has gone: its signal ends the watcher


def stamp():
    return time.strftime("[%H:%M:%S] ")


def named(status):
    if status >= 0:
        return f"status {status}"
    try:
        return signal.Signals(-status).name
    except ValueError:
        return f"signal {-status}"


def heard_from(line):
    """What a held child has said since, without waiting."""
    try:
        return line.recv(len(READY), socket.MSG_DONTWAIT)
    except OSError:
        return b""


def unread():
    """Whether standard output is a pipe that nobody reads any more (`fortis check --watch . | head`)."""
    try:
        if not stat.S_ISFIFO(os.fstat(1).st_mode):
            return False
        poll = select.poll()
        poll.register(1, 0)
        return any(event & (select.POLLERR | select.POLLHUP) for _, event in poll.poll(0))
    except OSError:
        return True


def command(words, held=False):
    """The round's command: `fortis` again, or for a program this file, which runs `fortis` with the program held. Python
    is started as it was for the watcher, with the folder for its compiled modules where one was named: a toolchain
    that this user cannot write to has none of its own."""
    flags = (["-I"] if sys.flags.isolated else []) + (["-X", f"pycache_prefix={sys.pycache_prefix}"] if sys.pycache_prefix else [])
    return [sys.executable, *flags, os.path.abspath(__file__) if held else COMMAND, *words]


def operands(cmd, rest):
    """The files and packages that the command's words name, and its baseline; ValueError as the command gives it."""
    from checker import api
    if "--target" in rest:                                 # `check --target T`, which fortisc reads
        i = rest.index("--target")
        rest = rest[:i] + rest[i + 2:]
    options, rest = api.options(rest)
    if cmd == "test":
        from interpreter import testing
        _, rest = testing.options(rest)
    paths = [a for a in rest if a not in ("--vm", "--tests")] if cmd == "run" else rest
    if not paths:
        raise ValueError("a source file or package is required")
    if cmd == "test" and len(paths) > 1 and os.path.isdir(paths[0]) and not all(os.path.exists(a) for a in paths[1:]):
        paths = paths[:1]                                  # `test DIR MODULE...`
    for path in paths + ([options.baseline] if options.baseline else []):
        if not os.path.exists(path):
            raise ValueError(f"{path}: no such file or directory")
        if not os.path.isdir(path) and not os.path.isfile(path):
            raise ValueError(f"--watch needs a file or a package that can be read again, and {path} is neither")
    return paths + ([options.baseline] if options.baseline else [])


def main(cmd, rest, program, fmt, no_check, enclosing, render=None):
    """`fortis CMD --watch`, given the command's other words, the program's arguments and what `fortis` took out, and how
    it finds a module's package and writes a record's text."""
    if os.name != "posix":
        sys.stderr.write(f"fortis {cmd}: --watch needs Linux or macOS\n")
        return 2
    for word in rest:
        option = "--mutants" if word.startswith("--mutants") else word
        if option in WHY_NOT:
            sys.stderr.write(f"fortis {cmd}: --watch does not go with {word}: {WHY_NOT[option]}\n")
            return 2
    try:
        targets = operands(cmd, rest)
    except ValueError as error:
        sys.stderr.write(f"fortis {cmd}: {error}\n")
        return 2
    words = [cmd, *(["--format", fmt] if fmt else []), *(["--no-check"] if no_check else []), *rest]
    if cmd == "run":
        words += ["--", *program]
    speak = fmt == "text" or (fmt is None and sys.stderr.isatty())
    inputs = Inputs(cmd, targets, enclosing, tests=cmd != "run" or "--tests" in rest)
    # the daemon reads the path that the system finds: one that `fortis` refuses (LR 4.1) is the plain command's to refuse
    whole = cmd == "check" and len(rest) == 1 and os.path.isdir(rest[0]) and os.path.samefile(rest[0], os.path.abspath(rest[0]))
    package = rest[0] if whole and os.path.isfile(DAEMON) else None
    with Watcher(cmd, words, inputs, speak, record_colour.wanted(sys.stderr), package, render) as watcher:
        status = watcher.watch()
    if watcher.stops and watcher.stops[0] != signal.SIGINT:
        signal.signal(watcher.stops[0], signal.SIG_DFL)    # everything is ended: end as the signal ends a process
        os.kill(os.getpid(), watcher.stops[0])
    if watcher.stops and speak and sys.stderr.isatty():
        sys.stderr.write("\n")                             # after the terminal's `^C`
    return status


if __name__ == "__main__":                                 # a held program: `fortis` itself, told to hold
    import hosttext
    hosttext.utf8_stdio()
    import importlib.machinery
    import importlib.util
    loader = importlib.machinery.SourceFileLoader("fortis_command", COMMAND)
    fortis = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
    loader.exec_module(fortis)
    fortis.HELD = hold
    sys.exit(fortis.entry(sys.argv[1:]))
