"""How the gate's tools start the toolchain and bound a child on this host (D-1789, X-1234).

On POSIX every command is exactly what it was before this module: `bin/fortis` runs as a program through its `#!`
line, a child's deadline is coreutils `timeout`, and `fortisc` has no suffix. Windows differs in three ways. It cannot
execute the `bin/fortis` script, so the script runs through this interpreter, `[python, "-I", script]`, as
docset_check.py and acceptance/run.py already launch it everywhere. It resolves `timeout` to System32's unrelated
`timeout.exe` before PATH, so there is no wrapper: the caller's own Python deadline applies (subprocess's `timeout=`,
or `watch` for a server the caller stops). And it names the executable `fortisc.exe`, so a path the caller tests for
existence takes the host's suffix. A POSIX host without coreutils `timeout` is treated as Windows is there: macOS's base
system has none, and Homebrew's coreutils names it `gtimeout` (`timeout_tool`; D-2211).

A served program is asked to stop as an operator asks it (Platform 2.3; X-1232): on POSIX with SIGTERM, as before. On
Windows, Python's SIGTERM is `TerminateProcess`, a hard kill that no program can answer, so the caller starts the
program in a process group of its own (`served`) and sends that group a console Ctrl-Break (`shutdown`), which every
backend's host takes as its shutdown request there.

Every function takes the host (`sys.platform` when omitted), so its Windows answers are unit-tested on any host
(tests/python/foundation/test_hostcmd.py).
"""
import os
import queue
import shutil
import signal
import sys
import threading

# The reference toolchain's command scripts: run through an interpreter on Windows.
SCRIPTS = ("fortis",)
# Windows' values, which Python defines only there: Popen's flag for a new process group, and the console event
CREATE_NEW_PROCESS_GROUP = 0x00000200
CTRL_BREAK_EVENT = 1


def windows(host=None) -> bool:
    return (sys.platform if host is None else host) == "win32"


def executable(path, host=None) -> str:
    """`path` as a string, with the host's executable suffix: `.exe` on Windows (unless it has it), nothing elsewhere."""
    path = str(path)
    return path + ".exe" if windows(host) and not path.lower().endswith(".exe") else path


def script(path) -> bool:
    """Whether `path` names one of the toolchain's command scripts (`bin/fortis`), whichever separator it uses."""
    return os.path.basename(str(path).replace("\\", "/")) in SCRIPTS


def command(program, host=None, python=None) -> list:
    """The argv prefix that runs a toolchain program, `bin/fortis` or an executable such as `fortisc`: on POSIX the
    program's path alone, as before; on Windows the script through the interpreter, or the executable's `.exe`."""
    program = str(program)
    if not windows(host):
        return [program]
    if script(program):
        return [python or sys.executable, "-I", program]
    return [executable(program, host)]


def timeout_tool(host=None):
    """The name of coreutils `timeout` on this host's PATH: `timeout`, or `gtimeout` where only Homebrew's coreutils
    provides it (macOS's base system has neither). None on Windows, whose `timeout` is System32's unrelated
    `timeout.exe`, and on a POSIX host with neither, where the caller's Python deadline bounds the child (D-2211)."""
    if windows(host):
        return None
    return next((name for name in ("timeout", "gtimeout") if shutil.which(name)), None)


def deadline(*limit, host=None) -> list:
    """The argv prefix that bounds a child with coreutils `timeout` and these arguments (`deadline("10m")`,
    `deadline("--foreground", "120s")`); none where the host has no `timeout` (Windows; `timeout_tool`), so the
    caller's Python deadline must bound the child."""
    tool = timeout_tool(host)
    return [] if tool is None else [tool, *limit]


def watch(process, seconds, host=None):
    """Where `deadline` gives no wrapper (Windows, or a POSIX host without coreutils `timeout`), a timer that kills
    `process` (a Popen) after `seconds`, standing in for it; it returns the timer, which the caller may cancel. Where
    the wrapper bounds the process already, it starts nothing and returns None."""
    if timeout_tool(host) is not None:
        return None

    def expire():
        if process.poll() is None:
            try:
                process.kill()
            except OSError:
                pass                      # it ended between the poll and the kill

    timer = threading.Timer(seconds, expire)
    timer.daemon = True
    timer.start()
    return timer


def served(host=None) -> dict:
    """Popen's keyword arguments for a program the caller stops with `shutdown`: on Windows a process group of its own
    (a console Ctrl-Break reaches only that group), on POSIX none, as before."""
    return {"creationflags": CREATE_NEW_PROCESS_GROUP} if windows(host) else {}


def shutdown(process, host=None):
    """Ask a served program (a Popen started with `served`) to stop gracefully: SIGTERM on POSIX, as before; on
    Windows a console Ctrl-Break to its process group, the shutdown request the hosts take there (X-1232). A program
    that has already ended is left alone, as Popen.send_signal leaves it."""
    process.send_signal(getattr(signal, "CTRL_BREAK_EVENT", CTRL_BREAK_EVENT) if windows(host) else signal.SIGTERM)


def threads(pid, proc="/proc"):
    """What each thread of the process `pid` is doing, read from Linux's /proc, which the process's parent may read: its
    name, state (R running, S asleep, D waiting in the kernel), its CPU seconds and the kernel function it waits in. A
    server that has not answered is hung, or waiting for input, when every thread sleeps (its wait says which), and still
    working when one runs. Empty where there is no such directory (another host, or a process that has ended)."""
    base = os.path.join(proc, str(pid), "task")
    try:
        tids = sorted(os.listdir(base), key=int)
    except (OSError, ValueError):
        return []
    tick = os.sysconf("SC_CLK_TCK") if hasattr(os, "sysconf") else 100
    out = []
    for tid in tids:
        try:
            with open(os.path.join(base, tid, "stat"), encoding="utf-8", errors="replace") as f:
                stat = f.read()
            with open(os.path.join(base, tid, "wchan"), encoding="utf-8", errors="replace") as f:
                wchan = f.read().strip()
            name, fields = stat[stat.index("(") + 1:stat.rindex(")")], stat[stat.rindex(")") + 2:].split()
            seconds = (int(fields[11]) + int(fields[12])) / tick
        except (OSError, ValueError, IndexError):
            continue
        out.append(f"{name} {fields[0]} {seconds:.1f} s {wchan if wchan not in ('', '0') else '-'}")
    return out


class Reader:
    """A child's output pipe, read on a thread of its own, so that its caller waits for the next bytes under a deadline
    on every host: `select` waits for a pipe on POSIX only, and Windows' takes sockets alone (D-2219)."""

    def __init__(self, stream):
        self.chunks = queue.Queue()
        self.ended = False
        # The thread reads a descriptor of its own, never the stream's number. It read that number, so when the caller's
        # stream was closed (as collecting it closes it) while the thread was between reads, the number was free, the
        # next pipe opened for another child took it, and this thread read that child's output, which its own reader
        # never saw: 1.1.0-rc.1's mcp step waited 300 s for an answer the server had given.
        self.thread = threading.Thread(target=self._pump, args=(os.dup(stream.fileno()),), daemon=True)
        self.thread.start()

    def _pump(self, fd):
        try:
            while True:
                try:
                    chunk = os.read(fd, 1 << 16)
                except OSError:
                    chunk = b""
                self.chunks.put(chunk)
                if not chunk:
                    return
        finally:
            os.close(fd)

    def read(self, seconds):
        """The next bytes the child wrote; b"" once its output has ended; None when nothing came within `seconds`."""
        if self.ended:
            return b""
        try:
            chunk = self.chunks.get(timeout=max(0.0, seconds))
        except queue.Empty:
            return None
        self.ended = not chunk
        return chunk


# Windows' command line holds 32,767 characters (CreateProcess); a batch leaves room to spare
COMMAND_LINE = 32_000


def batches(prefix, items, host=None, limit=None) -> list:
    """`items` (the files a tool hands one command) as the batches whose command line, `prefix` first, this host takes:
    on POSIX one batch, the whole list, as before; on Windows as many as its command-line limit needs, since a corpus
    in one command line passed it and the launch failed (WinError 206; D-2218). Each batch holds one item at least."""
    import subprocess
    items = list(items)
    if not windows(host) or not items:
        return [items]
    limit = COMMAND_LINE if limit is None else limit
    fixed = len(subprocess.list2cmdline([str(a) for a in prefix]))
    out, batch, size = [], [], fixed
    for item in items:
        width = len(subprocess.list2cmdline([str(item)])) + 1
        if batch and size + width > limit:
            out.append(batch)
            batch, size = [], fixed
        batch.append(item)
        size += width
    out.append(batch)
    return out


def run_batches(prefix, items, host=None, **kwargs):
    """subprocess.run of `prefix` with each of `batches(prefix, items)` in turn: one run on POSIX; on Windows its runs'
    output streams in order and the first failing status, as one CompletedProcess. A tool whose command reports each
    file on its own reads the result as it read the single run's."""
    import subprocess
    runs = [subprocess.run([*prefix, *batch], **kwargs) for batch in batches(prefix, items, host)]
    if len(runs) == 1:
        return runs[0]
    join = (lambda parts: None if parts[0] is None else (b"" if isinstance(parts[0], bytes) else "").join(parts))
    return subprocess.CompletedProcess([*prefix, *items], next((r.returncode for r in runs if r.returncode), 0),
                                       join([r.stdout for r in runs]), join([r.stderr for r in runs]))


# ---- bounds that a loaded machine does not stretch -------------------------------------------------------------------
# A child's wall-clock deadline is stretched by every other process on the machine: on a loaded host a check that is
# well within its bound on an idle one runs out of wall time without doing more work. These two bound what a test means
# to bound. `run_cpu_bounded` stops a child that computes too long (the CPU time it spends, whatever the load);
# `wait_working` ends the wait for a child that sits idle, waiting on something that will not come (asleep and spending
# no CPU), while a child that waits only for a CPU is working. Each keeps a wall-clock backstop for a child that hangs
# in a way neither sees. Both are Linux's (/proc, RLIMIT_CPU); elsewhere the wall clock bounds, as before.


def run_cpu_bounded(argv, cpu_seconds, wall_seconds=600, host=None, **kwargs):
    """subprocess.run of `argv`, the child stopped (SIGXCPU) once it has spent `cpu_seconds` of CPU time, its children
    started after it with it, and at `wall_seconds` of wall time as a backstop. Off Linux, the wall deadline is
    `cpu_seconds`, as a plain `timeout=cpu_seconds` was."""
    import subprocess
    host = sys.platform if host is None else host
    if not host.startswith("linux"):
        return subprocess.run(argv, timeout=cpu_seconds, **kwargs)
    import resource
    kwargs.setdefault("stdout", subprocess.PIPE if kwargs.pop("capture_output", False) else None)
    if kwargs["stdout"] is subprocess.PIPE:
        kwargs.setdefault("stderr", subprocess.PIPE)
    with subprocess.Popen(argv, **kwargs) as p:
        try:
            resource.prlimit(p.pid, resource.RLIMIT_CPU, (int(cpu_seconds), int(cpu_seconds) + 5))
        except (OSError, ValueError):
            pass                    # the child has already ended
        try:
            out, err = p.communicate(timeout=wall_seconds)
        except subprocess.TimeoutExpired:
            p.kill()
            out, err = p.communicate()
            raise subprocess.TimeoutExpired(argv, wall_seconds, output=out, stderr=err)
        return subprocess.CompletedProcess(argv, p.returncode, out, err)


def tree_progress(pid):
    """(CPU ticks spent, whether any process is runnable) of `pid` and every process below it, from /proc; None when
    `pid` has ended."""
    parents, stats = {}, {}
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            with open(f"/proc/{d}/stat", "rb") as f:
                raw = f.read().decode("utf-8", "replace")
        except OSError:
            continue
        rest = raw[raw.rindex(")") + 2:].split()
        parents[int(d)] = int(rest[1])
        stats[int(d)] = (rest[0], int(rest[11]) + int(rest[12]))
    if pid not in stats:
        return None
    tree, frontier = {pid}, {pid}
    while frontier:
        frontier = {p for p, pp in parents.items() if pp in frontier and p not in tree}
        tree |= frontier
    return sum(stats[p][1] for p in tree if p in stats), any(stats[p][0] == "R" for p in tree if p in stats)


def wait_working(process, idle_seconds, wall_seconds=600, host=None, poll=0.1):
    """Wait for `process` to end, as long as it works: True when it ends; False once it (with the processes below it) has
    been idle, asleep and spending no CPU, for `idle_seconds` in a row, or at `wall_seconds`. A process that is runnable
    is working even while it waits for a CPU. Off Linux, False at `idle_seconds` of wall time."""
    import time
    host = sys.platform if host is None else host
    if not host.startswith("linux"):
        try:
            process.wait(timeout=idle_seconds)
            return True
        except Exception:  # noqa: BLE001  (subprocess.TimeoutExpired)
            return False
    start = last = time.monotonic()
    seen = None
    while time.monotonic() - start < wall_seconds:
        if process.poll() is not None:
            return True
        now = tree_progress(process.pid)
        if now is None:
            process.wait()
            return True
        ticks, runnable = now
        if runnable or seen is None or ticks != seen:
            last = time.monotonic()
        seen = ticks
        if time.monotonic() - last >= idle_seconds:
            return process.poll() is not None
        time.sleep(poll)
    return process.poll() is not None
