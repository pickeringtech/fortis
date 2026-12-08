"""What a check that runs its cases at once (parallel.py) needs besides: its native builds one at a time, sections
whose checks keep their printed order, and a captured child's output written where the child would have written it.

`fortisc native FILE` builds FILE in a crate under build/native-prod (and `fortisc build`, `fortis build` under
build/native-build), named after the file, beside every other program's, in one Cargo target directory that Cargo
locks while it builds. Cases that ran one after another never built at once; run at once, two could build programs of
one name into one crate, and a case would wait for another's build (a cold runtime takes minutes) inside its own
deadline. So a case holds the step's `native_lock` for the whole native command: the native commands of a step still
run one at a time, each within its own deadline, while everything else the cases do runs at once.

    with chains.native_lock():                   # around `fortisc native PATH` (kind "build": around a native build)
        subprocess.run([FORTISC, "native", path], ...)

`sections` runs a tool's independent sections at once while their `expect` calls (the tools' check-and-print
function) are replayed in the order the sections were written in, so the printed lines and the report's rows are
those of the sections run one after another.
"""
import contextlib
import os

import parallel

LOCKS = os.path.join(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))), "build", "native-locks")


@contextlib.contextmanager
def native_lock(kind="prod"):
    """Hold the step's native build directory, build/native-<kind> (`prod`: `fortisc native`; `build`: `fortisc build`
    and `fortis build`), for a native command's whole run. A lock file under build/native-locks, so it holds across
    threads and worker processes alike."""
    os.makedirs(LOCKS, exist_ok=True)
    with open(os.path.join(LOCKS, f"native-{kind}.lock"), "a+b") as f:
        if os.name == "nt":
            import msvcrt
            while True:
                try:
                    f.seek(0)
                    msvcrt.locking(f.fileno(), msvcrt.LK_LOCK, 1)
                    break
                except OSError:
                    continue            # LK_LOCK gives up after ten seconds; the build it waits for is longer
            try:
                yield
            finally:
                f.seek(0)
                msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)
        else:
            import fcntl
            fcntl.flock(f.fileno(), fcntl.LOCK_EX)
            try:
                yield
            finally:
                fcntl.flock(f.fileno(), fcntl.LOCK_UN)


def native_kind(argv):
    """The native build directory a toolchain command builds in: `prod` for `fortisc native`, `build` for `fortisc build`
    and `fortis build`; None for any other command."""
    words = [os.path.basename(str(a)) for a in argv]
    for tool, action in zip(words, words[1:]):
        if tool in ("fortisc", "fortisc.exe") and action == "native":
            return "prod"
        if tool in ("fortisc", "fortisc.exe", "fortis") and action == "build":
            return "build"
    return None


def holding(argv):
    """The step's native_lock for a command that builds natively (native_kind), held for its whole run; for any other
    command, nothing."""
    kind = native_kind(argv)
    return native_lock(kind) if kind else contextlib.nullcontext()


class Recorder:
    """An `expect` for one section: it keeps each call, to be replayed in order."""

    def __init__(self):
        self.calls = []

    def __call__(self, *args, **kw):
        self.calls.append((args, kw))


def _section(fn):
    rec = Recorder()
    try:
        value = fn(rec)
    except BaseException as e:  # noqa: BLE001  (raised again at the section's turn, after its calls)
        return rec.calls, None, e
    return rec.calls, value, None


def sections(fns, expect, jobs):
    """Run each fn(expect) at once (threads), replaying the `expect` calls of each section, in the order of `fns`, to
    the real `expect`; return the sections' values. A section that raised has its calls replayed and its exception
    raised again there, and the sections after it are not replayed, as when they ran one after another."""
    values = []
    for calls, value, error in parallel.ordered(_section, list(fns), jobs):
        for args, kw in calls:
            expect(*args, **kw)
        if error is not None:
            raise error
        values.append(value)
    return values


def replay(output):
    """Write a child's captured (stdout, stderr) bytes straight to this process's standard streams, unbuffered, as the
    child would have written them had it inherited them: this process's own buffered prints keep their place."""
    out, err = output
    for fd, data in ((1, out), (2, err)):
        data = data if isinstance(data, bytes) else data.encode("utf-8")
        while data:
            n = os.write(fd, data)
            data = data[n:]
