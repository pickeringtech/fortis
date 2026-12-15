"""`fortis migrate [DIR] [--check] [--backends LIST]`: move a package to the next edition (Language Reference 4.8;
PROG-PRD-23; X-1246). compiler/crates/fortisc/src/migrate_cmd.rs is the same command in the production toolchain, and
prints the same lines.

A package that states no edition moves to edition 1; a package at edition N moves to N + 1 when this toolchain knows
it, and at the latest edition there is nothing to do. The command works on copies of the package and the dependency
directories it resolves, in a private working directory of its own:

1. before: the copy is checked, and its tests run on each backend of LIST (`interpreter`, `vm`, `native`; the
   reference toolchain's default is the interpreter). An application (`entry:`) is also built natively when LIST
   names `native`.
2. the rewrite: `fortisc fmt --write` over the package's `src/` and `tests/` modules (the release migrations of LR
   1.1 and the canonical layout), the manifest's `edition:` line, and, when the package has a lockfile, a lockfile for
   this toolchain (X-1326). Dependencies are never rewritten: each keeps its own edition.
3. after: the same checks and runs on the rewritten copy.

It writes the rewritten files into the package only when the check passes and every test passes, before and after,
and every backend gives the same test results both times. `--check` lists the edits, writes nothing, and exits 1 if
there are any. Exit status: 0 migrated or nothing to do, 1 refused (or edits listed by `--check`), 2 an invalid
invocation.

What it writes, and how (LR 4.8; X-1327, X-1336): only files the package alone holds, all or nothing. Each is a
regular file reached from the package's directory through no symbolic link, outside every dependency's directory,
with one name and not a file of any dependency, and every one is judged before anything is written; each replacement
is written whole to a new file beside its original, and only then is each renamed over its original, so a failure
before the renames leaves every original, and a rename that fails part way names the files changed. Its copies hold
the files the package digest reads (4.1), as fresh files of this user, in a working directory the operating system
makes private and unpredictable. Every run it makes has a deadline and runs in a process group of its own, which the
deadline ends whole. An operating-system error anywhere is a refusal that names it, never a crash. With `--format
json` each line is a record (X-1338).
"""
from __future__ import annotations

import json
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import diagnostics  # noqa: E402
import editions  # noqa: E402
import hostcmd  # noqa: E402
import package_lock  # noqa: E402
import project  # noqa: E402
import resolve  # noqa: E402

FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))
# the reference toolchain's command; a test that registers the test-only edition runs its own launcher instead (X-1328)
REFERENCE = [sys.executable, "-I", os.path.join(ROOT, "bin", "fortis")]
BACKENDS = ("interpreter", "vm", "native")
FORMATS = ("json", "text")
USAGE = "fortis migrate [DIR] [--check] [--backends interpreter,vm,native]"
# every run the command makes has a deadline: a native build gets the longest
DEADLINE = {"check": 600, "interpreter": 1800, "vm": 900, "native": 1800, "build": 1800, "fmt": 600}
# the edit a lockfile gets (X-1326)
RELOCKED = "locked to this toolchain"


class Usage(Exception):
    pass


class Refused(Exception):
    pass


def os_error(error: OSError) -> str:
    """An operating-system error as fortisc writes one: its text, then `(os error N)`."""
    if getattr(error, "errno", None):
        return f"{os.strerror(error.errno)} (os error {error.errno})"
    return str(error)


def options(argv, default_backends=("interpreter",)):
    """(directory or None, check, backends) from the command's arguments."""
    directory, check, backends = None, False, list(default_backends)
    i = 0
    while i < len(argv):
        a = argv[i]
        if a == "--check":
            check = True
        elif a == "--json":
            pass  # the record format, read by main
        elif a == "--backends" or a.startswith("--backends="):
            value = a.split("=", 1)[1] if "=" in a else (argv[i + 1] if i + 1 < len(argv) else "")
            i += 0 if "=" in a else 1
            backends = [b for b in value.split(",") if b]
            if not backends or any(b not in BACKENDS for b in backends) or len(set(backends)) != len(backends):
                raise Usage(f"--backends takes a list of {', '.join(BACKENDS)}, each once")
        elif a.startswith("-"):
            raise Usage(f"{a}: not an option of migrate")
        elif directory is None:
            directory = a
        else:
            raise Usage(f"{a}: migrate takes one package directory")
        i += 1
    return directory, check, [b for b in BACKENDS if b in backends]


def shown_name(directory):
    """The package directory as the command names it: as written, except that one spelt with a leading `.` or any
    `..` component is named by its normal absolute path, as fortisc names every such operand (4.1; X-1275). Without
    a directory the command names `.`."""
    if directory is None:
        return "."
    parts = re.split(r"[\\/]", directory)
    dotted = parts[0] == "." or ".." in parts
    return os.path.abspath(directory) if dotted and os.path.isdir(directory) else directory


def target(manifest):
    """(the heading, the edition to migrate to), or (the heading, None) when there is nothing to do."""
    if "edition" not in manifest:
        return "no edition stated; migrating to edition 1", 1
    stated = editions.parse(manifest["edition"])
    later = [e for e in editions.known() if e > stated]
    if not later:
        return f"edition {stated} is the latest; nothing to do", None
    return f"edition {stated}; migrating to edition {later[0]}", later[0]


def package_dirs(directory):
    """The package's directory and every dependency directory it resolves (standard packages have none), searched in
    the directory that holds the package however it is named (4.1; X-1275)."""
    try:
        graph, records = resolve.load_graph(directory, project.search_dir(directory))
    except project.ManifestError as error:
        raise Refused(f"before: {error}") from None
    if any(r.get("severity", "error") == "error" for r in records):
        raise Refused("before: " + "; ".join(sorted({f"{r['code']} {r['message']}" for r in records})))
    return [p.dir for p in graph]


def _write_new(path, data):
    """A new regular file of this user with `data`: never one that exists, never through a link."""
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
    fd = os.open(path, flags, 0o644)
    with os.fdopen(fd, "wb") as stream:
        stream.write(data)


def stage(dirs, into):
    """Copy the package (first) and its dependency directories into `into`, keeping their names, and return the copy of
    the package. A copy holds the files the package digest reads (4.1: no output directories, no directory link below
    a source root), so each copy has its package's digest; the package's own lockfile is copied too. Each file is a
    fresh one of this user, whatever the original's mode."""
    os.makedirs(into)
    copies = []
    for n, d in enumerate(dirs):
        copy = os.path.join(into, os.path.basename(os.path.normpath(d)))
        try:
            files = project.package_files(d)
        except project.ManifestError as error:
            raise Refused(f"cannot copy {d}: {error}") from None
        lock = os.path.join(d, package_lock.FILE)
        if n == 0 and os.path.isfile(lock):
            files.append(lock)
        os.makedirs(copy)
        for root in ("src", "tests"):
            if os.path.isdir(os.path.join(d, root)):
                os.makedirs(os.path.join(copy, root), exist_ok=True)
        for f in files:
            rel = os.path.relpath(f, d)
            dest = os.path.join(copy, rel)
            os.makedirs(os.path.dirname(dest), exist_ok=True)
            try:
                with open(f, "rb") as stream:
                    data = stream.read()
            except OSError as error:
                raise Refused(f"cannot copy {d}: {rel.replace(os.sep, '/')}: {os_error(error)}") from None
            _write_new(dest, data)
        copies.append(copy)
    return copies[0]


def relock(package):
    """When the staged package has a lockfile: verify its package pins, which the migration keeps, and write the
    lockfile of this toolchain in its place (X-1326). Its toolchain pins may name another toolchain of the set."""
    lock = os.path.join(package, package_lock.FILE)
    if not os.path.isfile(lock):
        return
    search = project.search_dir(package)
    found = package_lock.load_records(package, search, pins="packages")
    if found:
        raise Refused("the lockfile does not hold: " + "; ".join(sorted({f"{r['code']} {r['message']}" for r in found})))
    try:
        computed, records = package_lock.Lock.compute(package, search)
    except project.ManifestError as error:
        raise Refused(f"cannot lock: {error}") from None
    if records:
        raise Refused("cannot lock: " + "; ".join(sorted({f"{r['code']} {r['message']}" for r in records})))
    with open(lock, "w", encoding="utf-8", newline="") as stream:
        stream.write(computed.render())


def sources(package):
    """The package's modules, relative to it with `/`, in path order."""
    out = []
    for root in ("src", "tests"):
        for base, dirs, files in os.walk(os.path.join(package, root)):
            dirs.sort()
            out.extend(os.path.relpath(os.path.join(base, f), package).replace(os.sep, "/") for f in files if f.endswith(".ft"))
    return sorted(out)


def stop_group(proc):
    """End a run and everything it started: its process group on POSIX (the run leads a session of its own), its
    process tree on Windows. Returns None, or why the group could not be stopped (X-1336): the run itself is then
    stopped, and the refusal says so."""
    if os.name == "posix":
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        except OSError as error:
            proc.kill()
            return os_error(error)
    else:
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(proc.pid)], capture_output=True, timeout=60)
        proc.kill()
    return None


def run(args, what, seconds=None):
    """Run one of the command's runs to its end or its deadline, in a process group of its own: a run past its
    deadline is ended with everything it started, while it is still unreaped, so the group it names is its own, and
    refused (X-1327)."""
    seconds = DEADLINE[what] if seconds is None else seconds
    group = {"start_new_session": True} if os.name == "posix" else {"creationflags": hostcmd.CREATE_NEW_PROCESS_GROUP}
    try:
        proc = subprocess.Popen([str(a) for a in args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace", **group)
    except OSError as error:
        raise Refused(f"cannot run {what}: {os_error(error)}") from None
    try:
        out, err = proc.communicate(timeout=seconds)
    except subprocess.TimeoutExpired:
        failed = stop_group(proc)
        try:
            proc.communicate(timeout=30)
        except subprocess.TimeoutExpired:
            # a process that left the group holds the streams: they are closed, and the run is reaped
            proc.stdout.close()
            proc.stderr.close()
            proc.wait()
        if failed:
            raise Refused(f"{what} did not finish in {seconds} s, and its process group was not stopped: {failed}") from None
        raise Refused(f"{what} did not finish in {seconds} s") from None
    return subprocess.CompletedProcess(proc.args, proc.returncode, out, err)


def rewrite(package, edition):
    """Apply the rewrite to a staged copy: (path, what changed) for each edit, in path order, then the manifest and
    the lockfile."""
    lock = os.path.join(package, package_lock.FILE)
    before = {p: open(os.path.join(package, p), "rb").read() for p in sources(package)}
    old_lock = open(lock, "rb").read() if os.path.isfile(lock) else None
    edits = []
    if before:
        roots = [os.path.join(package, r) for r in ("src", "tests") if os.path.isdir(os.path.join(package, r))]
        done = run([FORTISC, "fmt", "--write"] + roots, "fmt")
        if done.returncode != 0:
            lines = done.stderr.splitlines()
            reasons = [l for l in lines if "not formatted" in l or "refus" in l] or lines[-1:]
            raise Refused("fmt refused: " + "; ".join(l.replace(package + os.sep, "") for l in reasons))
        for p in sorted(before):
            if open(os.path.join(package, p), "rb").read() != before[p]:
                edits.append((p, "rewritten by fmt"))
    manifest = os.path.join(package, "project.yaml")
    try:
        text = open(manifest, encoding="utf-8", newline="").read()
    except OSError as error:
        raise Refused(f"cannot read the manifest: {os_error(error)}") from None
    stated = editions.edition_line(text, edition)
    if stated != text:
        try:
            with open(manifest, "w", encoding="utf-8", newline="") as stream:
                stream.write(stated)
        except OSError as error:
            raise Refused(f"cannot write the copy's manifest: {os_error(error)}") from None
        edits.append(("project.yaml", f"edition: {edition}"))
    if old_lock is not None:
        relock(package)
        if open(lock, "rb").read() != old_lock:
            edits.append((package_lock.FILE, RELOCKED))
    return edits


def records(text):
    out = []
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("record: "):
            line = line[len("record: "):]
        if line.startswith("{"):
            try:
                out.append(json.loads(line))
            except json.JSONDecodeError:
                continue
    return out


def observe(package, backends, application, reference=True, scratch=None):
    """What the package does: its check, and its tests' results on each backend. Raises Refused when the check
    fails, a run does not finish, or a test fails."""
    checker = REFERENCE + ["check", "--format", "json", package] if reference else [FORTISC, "check", "--format", "json", package]
    checked = run(checker, "check")
    errors = sorted({r["code"] for r in records(checked.stdout) if r.get("severity", "error") == "error" and "code" in r})
    if checked.returncode != 0 or errors:
        raise Refused(f"check failed ({', '.join(errors) or 'exit ' + str(checked.returncode)})")
    seen = {}
    for backend in backends:
        if backend == "interpreter":
            args = REFERENCE + ["test", "--format", "json", package]
        elif backend == "vm":
            args = [FORTISC, "test", "--format", "json", package]
        else:
            args = [FORTISC, "native", package, "--tests"]
        ran = run(args, backend)
        found = records(ran.stdout + "\n" + ran.stderr)
        results = sorted((r.get("test", ""), r.get("case", ""), r.get("status", "")) for r in found if r.get("kind") == "test-result")
        failed = [t for t in results if t[2] != "pass"]
        if failed or ran.returncode != 0:
            what = f"{len(failed)} test{'s' if len(failed) != 1 else ''} failed" if failed else f"the tests did not run (exit {ran.returncode})"
            raise Refused(f"{what} ({backend})")
        seen[backend] = results
    built = False
    if application and "native" in backends:
        scratch = scratch or os.path.join(os.path.dirname(package), "scratch")
        os.makedirs(scratch, exist_ok=True)
        program = os.path.join(scratch, "program")
        done = run([FORTISC, "build", "--format", "json", "--out", program, package], "build")
        if done.returncode != 0 or not os.path.exists(program):
            codes = sorted({r["code"] for r in records(done.stdout) if "code" in r})
            raise Refused(f"the native build failed ({', '.join(codes) or 'exit ' + str(done.returncode)})")
        built = True
    return {"tests": seen, "built": built}


def describe(observed):
    parts = ["check passed"]
    for backend, results in observed["tests"].items():
        n = len(results)
        parts.append(f"no tests ({backend})" if n == 0 else f"{n} test{'s' if n != 1 else ''} passed ({backend})")
    if observed["built"]:
        parts.append("built natively")
    return "; ".join(parts)


class Partial(Exception):
    """A replacement that could not be renamed over its original after others were: the files changed, and the files
    left as they were, the failed one first (X-1336)."""

    def __init__(self, why, changed, unchanged):
        super().__init__(why)
        self.changed, self.unchanged = changed, unchanged


def dependency_files(dependencies):
    """(each dependency's real directory, the (device, inode) of every file it holds) (X-1336): each directory is
    resolved, and each file the package digest reads in it is identified as the digest reads it, through links. A
    dependency that cannot be resolved or read is refused, never left out of what migrate protects."""
    real, files = [], set()
    for d in dependencies:
        try:
            resolved = os.path.realpath(d, strict=True)
            if not os.path.isdir(resolved):
                raise NotADirectoryError(20, os.strerror(20))
            for f in project.package_files(d):
                found = os.stat(f)
                files.add((found.st_dev, found.st_ino))
        except OSError as error:
            raise Refused(f"cannot resolve the dependency {d}: {os_error(error)}") from None
        except project.ManifestError as error:
            raise Refused(f"cannot resolve the dependency {d}: {error}") from None
        real.append(resolved)
    return real, files


def inspect(directory, path):
    """The file `path` names below the package's directory, by lstat (X-1327): reached through no link, each name
    above it a directory, and itself a regular file. Returns (its path, its lstat); raises Refused otherwise."""
    parts = path.split("/")
    current, inspected = directory, None
    for i, part in enumerate(parts):
        current = os.path.join(current, part)
        try:
            inspected = os.lstat(current)
        except OSError as error:
            raise Refused(f"{path}: {os_error(error)}") from None
        if stat.S_ISLNK(inspected.st_mode):
            raise Refused(f"{path}: reached through a link ({'/'.join(parts[:i + 1])}); migrate writes only regular files inside the package")
        if i < len(parts) - 1 and not stat.S_ISDIR(inspected.st_mode):
            raise Refused(f"{path}: {'/'.join(parts[:i + 1])} is not a directory")
    if not stat.S_ISREG(inspected.st_mode):
        raise Refused(f"{path}: not a regular file; migrate writes only regular files inside the package")
    return current, inspected


def destinations(directory, paths, dependencies):
    """Judge every file the migration writes, before writing any (X-1327, X-1336): each is a regular file reached
    from the package's directory through no link, the package's alone (one name, and no dependency's file), outside
    every dependency's directory, and this user may write it (it is opened for writing, and the file opened is the file
    inspected). Returns [(path, its path from here, its lstat)]; raises Refused otherwise."""
    real_dependencies, dependency_ids = dependency_files(dependencies)
    judged = []
    for path in paths:
        current, inspected = inspect(directory, path)
        real = os.path.realpath(current)
        if any(real == d or real.startswith(d + os.sep) for d in real_dependencies):
            raise Refused(f"{path}: inside a dependency's directory; migrate never rewrites a dependency")
        # a file another name shares, a dependency's above all, is not the package's to change (POSIX hosts, where
        # both toolchains read a file's links and identity)
        if os.name == "posix" and (inspected.st_dev, inspected.st_ino) in dependency_ids:
            raise Refused(f"{path}: a dependency's file; migrate never rewrites a dependency")
        if os.name == "posix" and inspected.st_nlink > 1:
            raise Refused(f"{path}: a file with {inspected.st_nlink} names (a hard link); migrate writes only files the package alone names")
        try:
            fd = os.open(current, os.O_WRONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0))
        except OSError as error:
            raise Refused(f"{path}: {os_error(error)}") from None
        try:
            opened = os.fstat(fd)
        finally:
            os.close(fd)
        if (opened.st_dev, opened.st_ino) != (inspected.st_dev, inspected.st_ino) or not stat.S_ISREG(opened.st_mode):
            raise Refused(f"{path}: changed while migrate ran")
        judged.append((path, current, inspected))
    return judged


def _replacement(destination, data, inspected):
    """A new file beside `destination`, holding all of `data` on disk, with the original's mode and, on POSIX, its
    owner and group: its path. Never one that exists, never through a link (X-1336)."""
    folder = os.path.dirname(destination)
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
    for _ in range(32):
        name = os.path.join(folder, f".fortis-migrate-{os.urandom(8).hex()}")
        try:
            fd = os.open(name, flags, 0o600)
        except FileExistsError:
            continue
        break
    else:
        raise FileExistsError(17, os.strerror(17))
    try:
        view = memoryview(data)
        while view:
            view = view[os.write(fd, view):]
        if os.name == "posix":
            made = os.fstat(fd)
            if (made.st_uid, made.st_gid) != (inspected.st_uid, inspected.st_gid):
                os.fchown(fd, inspected.st_uid, inspected.st_gid)
            os.fchmod(fd, stat.S_IMODE(inspected.st_mode))
        os.fsync(fd)
    except BaseException:
        os.close(fd)
        _remove(name)
        raise
    os.close(fd)
    return name


def _remove(path):
    try:
        os.unlink(path)
    except OSError:
        pass


def write_back(directory, copy, edits, dependencies, make=None, rename=None):
    """Replace each edited file of the package with the copy's, all or nothing (X-1327, X-1336): every destination is
    judged, then every replacement is written completely to a new file beside its original, and only then is each
    renamed over its original, in the order of the edits. A failure before the renames removes the new files and
    leaves every original as it was (Refused); a rename that fails after others raises Partial, naming the files
    changed and the files left as they were. `make` and `rename` are given only by a test that fails one."""
    make, rename = make or _replacement, rename or os.replace
    judged = destinations(directory, [p for p, _ in edits], dependencies)
    data = {}
    for path, _ in edits:
        try:
            with open(os.path.join(copy, path), "rb") as stream:
                data[path] = stream.read()
        except OSError as error:
            raise Refused(f"reading the copy: {path}: {os_error(error)}") from None
    made = []
    try:
        for path, current, inspected in judged:
            try:
                made.append(make(current, data[path], inspected))
            except OSError as error:
                raise Refused(f"writing the package: {path}: {os_error(error)}") from None
        # what was judged is still what is there, just before the first rename
        for path, current, inspected in judged:
            now = inspect(directory, path)[1]
            if (now.st_dev, now.st_ino) != (inspected.st_dev, inspected.st_ino):
                raise Refused(f"{path}: changed while migrate ran")
    except BaseException:
        for name in made:
            _remove(name)
        raise
    for k, ((path, current, _), name) in enumerate(zip(judged, made)):
        try:
            rename(name, current)
        except OSError as error:
            for rest in made[k:]:
                _remove(rest)
            if k == 0:
                raise Refused(f"writing the package: {path}: {os_error(error)}") from None
            raise Partial(f"{path}: {os_error(error)}", [p for p, _, _ in judged[:k]], [p for p, _, _ in judged[k:]]) from None


def render(record):
    """A line the command prints, as text: the text of its record (X-1338)."""
    if record["kind"] == "migrate-run":
        return f"  {record['stage']}: {record['message']}"
    if record["kind"] == "migrate-edit":
        return f"  {record['path']}: {record['edit']}"
    return f"{record['package']}: {record['message']}"


def json_line(record):
    """A line the command prints, as JSON: its record, as every record is written, compact (`fortisc migrate` writes the
    same)."""
    return diagnostics.record_json(record)


def migrate(directory, check, backends, reference=True, out=print, emit=None):
    """The command, on a package directory (None: the current one): returns its exit status. Each line it prints is a
    record (X-1338): `emit` receives the records, else `out` their text."""
    say = emit or (lambda record: out(render(record)))
    shown = shown_name(directory)
    directory = project.absolute_path(shown)
    if not os.path.isfile(os.path.join(directory, "project.yaml")):
        raise Usage(f"{shown}: no project.yaml; migrate takes a package directory")
    manifest = project.read_manifest(os.path.join(directory, "project.yaml"))
    heading, edition = target(manifest)
    stated = editions.parse(manifest["edition"]) if "edition" in manifest else None
    say({"kind": "migrate-plan", "package": shown, "message": heading, "edition": stated, "target": edition})
    if edition is None:
        return 0

    def result(status, message, **fields):
        say(dict({"kind": "migrate-result", "package": shown, "status": status, "message": message}, **fields))

    def run_line(stage_name, observed):
        say({"kind": "migrate-run", "package": shown, "stage": stage_name, "message": describe(observed),
             "tests": {b: len(r) for b, r in observed["tests"].items()}, "built": observed["built"]})

    def edit_lines(edits):
        for path, what in edits:
            say({"kind": "migrate-edit", "package": shown, "path": path, "edit": what})

    application = bool(manifest.get("entry"))
    try:
        try:
            scope = tempfile.TemporaryDirectory(prefix="fortis-migrate-", ignore_cleanup_errors=True)
        except OSError as error:
            raise Refused(f"cannot make a working directory: {os_error(error)}") from None
        with scope as work:
            try:
                dirs = package_dirs(directory)
                if check:
                    edits = rewrite(stage(dirs, os.path.join(work, "after")), edition)
                    edit_lines(edits)
                    if edits:
                        result("edits-listed", f"{len(edits)} edit{'s' if len(edits) != 1 else ''}; nothing written", edits=len(edits))
                    else:
                        result("no-edits", "no edits", edits=0)
                    return 1 if edits else 0
                before_copy = stage(dirs, os.path.join(work, "before"))
                try:
                    relock(before_copy)
                    before = observe(before_copy, backends, application, reference, os.path.join(work, "scratch-before"))
                except Refused as error:
                    raise Refused(f"before: {error}") from None
                run_line("before", before)
                after_copy = stage(dirs, os.path.join(work, "after"))
                edits = rewrite(after_copy, edition)
                edit_lines(edits)
                try:
                    after = observe(after_copy, backends, application, reference, os.path.join(work, "scratch-after"))
                except Refused as error:
                    raise Refused(f"after: {error}") from None
                run_line("after", after)
                differ = [b for b in backends if before["tests"].get(b) != after["tests"].get(b)]
                if differ:
                    raise Refused(f"the test results differ before and after ({', '.join(differ)})")
                write_back(directory, after_copy, edits, dirs[1:])
            except OSError as error:
                raise Refused(os_error(error)) from None
    except Refused as error:
        result("refused", f"not migrated, nothing written: {error}", reason=str(error))
        return 1
    except Partial as error:
        # some originals were replaced and the rest were not: each is named (X-1336)
        result("partly-migrated", f"partly migrated: {error}; changed: {', '.join(error.changed)}; unchanged: {', '.join(error.unchanged)}",
               reason=str(error), changed=error.changed, unchanged=error.unchanged)
        return 1
    except OSError as error:
        result("refused", f"not migrated, nothing written: {os_error(error)}", reason=os_error(error))
        return 1
    result("migrated", f"migrated to edition {edition}")
    return 0


def main(argv, as_json=None, reference=True, refusal=None, fmt=None):
    """The command; `fmt` is the value of `--format`, which bin/fortis takes out of the arguments."""
    try:
        if fmt is not None and fmt not in FORMATS:
            raise Usage(f"--format takes {' or '.join(FORMATS)}, not {fmt}")
        directory, check, backends = options(argv)
    except Usage as error:
        sys.stderr.write(f"fortis migrate: {error}\n{USAGE}\n")
        return 2
    as_json = (fmt == "json") if fmt else ("--json" in argv or (as_json if as_json is not None else not sys.stdout.isatty()))
    # a supplied path whose lexical normalisation names another existing directory is refused (4.1, X-1116)
    record = refusal(directory) if refusal and directory is not None else None
    if record:
        print(diagnostics.record_json(record, ascii=True) if as_json else diagnostics.render_text(dict(record, fields=dict(sorted(record["fields"].items())))))
        return 1
    if not os.path.exists(FORTISC):
        sys.stderr.write("fortis migrate: build the production tools first: run `make`, or cargo build --release --manifest-path compiler/Cargo.toml\n")
        return 3
    # the command's lines are records, written as JSON when the format is asked for by name (X-1338)
    lines_json = (fmt == "json") if fmt else "--json" in argv
    try:
        return migrate(directory, check, backends, reference, emit=(lambda record: print(json_line(record))) if lines_json else None)
    except Usage as error:
        sys.stderr.write(f"fortis migrate: {error}\n")
        return 2
    except project.ManifestError as error:
        record = resolve.manifest_record(error, os.path.join(project.absolute_path(shown_name(directory)), "project.yaml"))
        print(diagnostics.record_json(record, ascii=True) if as_json else diagnostics.render_text(dict(record, fields=dict(sorted(record["fields"].items())))))
        return 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
