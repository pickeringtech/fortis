"""v0.9 R1: the incremental daemon gives the batch check's records.

`python3 -I conformance/tools/daemon_check.py [--json] [--jobs N] [--only SUBSTRING]` drives `fortisd` (the daemon
`fortisc daemon DIR` runs) over every package of `conformance/packages`, the showcases and `examples/apps`, and
compares each reply with `fortisc check DIR --format json`, line for line and byte for byte:

1. `open`: the daemon's records equal the batch check's for the package as it is on disk. A package whose manifest
   does not load is the batch check's manifest record, not a protocol error.
2. Scripted edits of the package's first module, and of its last when it has more than one: a function added that
   names nothing declared (a new record), a line added above everything (every record of the module moves), the
   module emptied (what other modules import from it is gone), and the text restored. After each, the daemon's
   records equal the batch check's for the package with that text on disk.
3. **Changes on disk** (D-1749), for every tenth package: a module added on disk, then an edit of the first module,
   and the module removed again, then an edit: each reply equals the batch check of the package as it then is on
   disk, so the daemon reads the module set and the manifests again before an edit. Then **held texts** (D-1922):
   an edit nobody saved, (A) the manifest made not to load and restored, (B) that module's file removed and
   restored, each followed by an edit of another module: each reply is the batch check of the package with the
   held text saved over it (the manifest's record while it does not load), and `verify` finds nothing.
4. **A line that is not UTF-8** (D-1744) is answered with an error, and the session goes on.
5. `verify`: the deep comparison with a fresh database reports no difference.

Each reply's `digest` is the SHA-256 of its record lines joined by newlines. A package that uses the Dependency
injection kit, in a module of its own or of a dependency, is refused at `open` with the kit's message, naming a module
that uses it (v0.9 R1: full DI is v1.2), and only such a package. `open` lists every module an edit can name; a
package whose manifest does not load has none, and its record is checked at `open` alone.

Every worker checks its packages in a copy of the three trees under build/daemon-check/, so an edit written to disk
for the batch check is seen by nothing else; the records name the copy, in the daemon's replies and the batch check's
alike. Exit 0 only if every package agrees.
"""
import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import hostcmd  # noqa: E402
# by the host's executable names: fortisc.exe and fortisd.exe on Windows (D-2218)
FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))
FORTISD = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisd"))
TREES = ("conformance/packages", "examples/showcase", "examples/apps")
SCRATCH = os.path.join(ROOT, "build", "daemon-check")
TIMEOUT = 600

APPENDED = "\n\n// daemon_check: an added function that names nothing declared\nfunc daemonCheckEdit() Int => daemonCheckMissing\n"
ABOVE = "// daemon_check: a line added above everything\n"
DI_REFUSAL = "the Dependency injection kit is outside the daemon's scope"


def packages():
    """Every package directory of the three trees, relative to the repository with `/` on every host (the report's
    keys and `--only`'s text; D-2200), in order."""
    out = []
    for tree in TREES:
        for here, dirs, files in os.walk(os.path.join(ROOT, tree)):
            dirs[:] = sorted(d for d in dirs if d not in ("build", "target", "src", "tests"))
            if "project.yaml" in files:
                out.append(os.path.relpath(here, ROOT).replace(os.sep, "/"))
    return sorted(out)


def modules(pkg_dir):
    """The package's own module files (src/ and tests/), relative to the package directory with `/` on every host, as
    the daemon's protocol names them (`src/m.ft`; D-2200), in path order."""
    out = []
    for sub in ("src", "tests"):
        for here, dirs, files in os.walk(os.path.join(pkg_dir, sub)):
            dirs.sort()
            out.extend(os.path.relpath(os.path.join(here, f), pkg_dir).replace(os.sep, "/") for f in files if f.endswith(".ft"))
    return sorted(out)


def listed_modules(opened):
    """The modules `open` lists: `/` paths on every host, as the protocol names them (fortisd's `src/m.ft`; D-2200)."""
    return opened.get("modules", [])


def uses_di(text):
    """The kit's scan (fortis-di scan::uses_di), read independently: an `inject` slot, or a `context` declaration."""
    if "inject" not in text and "context" not in text:
        return False
    text = re.sub(r"//[^\n]*", "", text)
    if re.search(r"(?<![\w.\"])inject(?![\w\"])", text):
        return True
    return bool(re.search(r"(?m)^\s*(?:export\s+)?(?:(?:server|client|hybrid)\s+)?context\s+[A-Z]\w*", text))


def batch(pkg):
    r = subprocess.run([FORTISC, "check", pkg, "--format", "json"], capture_output=True, text=True, timeout=TIMEOUT, cwd=ROOT, encoding="utf-8")
    return [line for line in r.stdout.splitlines() if line.strip()]


def write(path, text):
    with open(path, "w", encoding="utf-8", newline="") as h:
        h.write(text)


def batch_with(pkg, held):
    """The batch check of the package with the texts the daemon holds saved over its files, the files restored
    after (a held text whose file is gone is saved there for the check, and removed again)."""
    full = os.path.join(ROOT, pkg)
    before = {}
    for f, text in held.items():
        p = os.path.join(full, f)
        before[p] = open(p, encoding="utf-8").read() if os.path.exists(p) else None
        write(p, text)
    try:
        return batch(pkg)
    finally:
        for p, text in before.items():
            if text is None:
                os.remove(p)
            else:
                write(p, text)


def kit_relevant(text):
    """Whether the kits may read this module's text while they elaborate another (query-db db.rs `kit_relevant`)."""
    return "model" in text or "where" in text or "application" in text


def held_scenarios(d, pkg, texts, listed):
    """D-1922: a text an edit gave and nobody saved is held across a reopen, and only the client's next edit of that
    file replaces it. (A) the manifest stops loading, then loads again; (B) the held module's file is removed, then
    restored with its old text; each followed by an edit of another module. Each reply is the batch check of the
    package with the held texts saved over it, and while the manifest does not load an edit is answered with its
    record. The held module is one the kits do not read while they elaborate another: the models kit reads a
    sibling's text from disk (D-1700, open for v1.0), which a removed file cannot give. The notes."""
    full = os.path.join(ROOT, pkg)
    plain = [f for f in listed if not kit_relevant(texts[f])]
    if not plain:
        return []
    first = plain[0]
    other = next((f for f in reversed(listed) if f != first), first)
    held = {first: texts[first] + APPENDED}
    manifest = os.path.join(full, "project.yaml")
    original = open(manifest, encoding="utf-8").read()
    notes = []

    def edit(f):
        held[f] = held.get(f, texts[f])
        return d.ask({"op": "edit", "file": f, "text": held[f]})

    try:
        notes += compare("D-1922: an edit nobody saved", batch_with(pkg, held), edit(first))
        write(manifest, original + "\ndaemon_check_not_a_key: 1\n")
        notes += compare("D-1922 A: the manifest stops loading, then an edit", batch_with(pkg, held), edit(other))
        write(manifest, original)
        notes += compare("D-1922 A: the manifest loads again, then an edit", batch_with(pkg, held), edit(other))
        os.remove(os.path.join(full, first))
        notes += compare("D-1922 B: the held module's file removed, then an edit", batch_with(pkg, held), edit(other))
        write(os.path.join(full, first), texts[first])
        notes += compare("D-1922 B: the file restored, then an edit", batch_with(pkg, held), edit(other))
        verify = d.ask({"op": "verify"})
        if not verify.get("ok") or verify.get("differences"):
            notes.append(f"D-1922: verify over the held texts: {json.dumps(verify)[:400]}")
    finally:
        write(manifest, original)
        write(os.path.join(full, first), texts[first])
    # the client's word: the file's own text again, so the steps after hold nothing the disk lacks
    d.ask({"op": "edit", "file": first, "text": texts[first]})
    return notes


def edits_of(pkg, files):
    """The scripted edits of the package's first module, and of its last: (file, text, label) in order."""
    out = []
    targets = files[:1] + (files[-1:] if len(files) > 1 else [])
    for f in targets:
        with open(os.path.join(pkg, f), encoding="utf-8") as h:
            text = h.read()
        out += [(f, text + APPENDED, f"{f}: a function added"), (f, ABOVE + text, f"{f}: a line added above"), (f, "", f"{f}: emptied"),
                (f, text, f"{f}: restored")]
    return out


class Daemon:
    """One `fortisd` session, a request at a time; the whole session runs under one deadline."""

    def __init__(self, pkg):
        self.proc = subprocess.Popen([FORTISD, pkg], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, cwd=ROOT, encoding="utf-8")
        self.proc.stdin.reconfigure(newline="\n")    # a request is one line ending in "\n" on every host (D-2201)
        self.timer = threading.Timer(TIMEOUT, self.proc.kill)
        self.timer.start()

    def ask(self, request):
        if isinstance(request, bytes):
            self.proc.stdin.flush()
            self.proc.stdin.buffer.write(request)
        else:
            self.proc.stdin.write(json.dumps(request) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            what = request["op"] if isinstance(request, dict) else repr(request)
            raise RuntimeError(f"fortisd gave no reply to {what} (exit {self.proc.poll()}): {self.proc.stderr.read()[-300:]}")
        return json.loads(line)

    def close(self):
        try:
            if self.proc.poll() is None:
                self.proc.stdin.write('{"op":"exit"}\n')
                self.proc.stdin.close()
            self.proc.wait(timeout=60)
        finally:
            self.timer.cancel()
            if self.proc.poll() is None:
                self.proc.kill()
                self.proc.wait()


def compare(label, want, got):
    """The notes on one check reply against the batch check's records."""
    if not got.get("ok"):
        return [f"{label}: {got.get('error')}"]
    notes = []
    lines = got["records"]
    if got.get("digest") != hashlib.sha256("\n".join(lines).encode()).hexdigest():
        notes.append(f"{label}: the digest is not that of the records")
    if lines != want:
        notes.append(f"{label}: daemon {len(lines)} records, batch {len(want)}")
        for x in [x for x in lines if x not in want][:2]:
            notes.append("   daemon only: " + x[:400])
        for x in [x for x in want if x not in lines][:2]:
            notes.append("   batch only:  " + x[:400])
        if sorted(lines) == sorted(want):
            notes.append("   the same records in another order")
    return notes


def check_package(pkg_rel, work, structural=False):
    """One package in the worker's copy: (verdict, notes)."""
    pkg = os.path.join(os.path.relpath(work, ROOT), pkg_rel)
    full = os.path.join(ROOT, pkg)
    files = modules(full)
    texts = {f: open(os.path.join(full, f), encoding="utf-8").read() for f in files}
    want = batch(pkg)
    d = Daemon(pkg)
    try:
        opened = d.ask({"op": "open"})
        if not opened.get("ok"):
            error = opened.get("error", "")
            named = error.split(": " + DI_REFUSAL)[0] if DI_REFUSAL in error else ""
            if named and os.path.isfile(os.path.join(ROOT, named)) and uses_di(open(os.path.join(ROOT, named), encoding="utf-8").read()):
                return "refused", []
            return "failed", [f"`open` refused: {error}"]
        if any(uses_di(t) for t in texts.values()):
            return "failed", ["a module uses the Dependency injection kit, but `open` did not refuse the package"]
        mode = opened.get("mode", "?")
        notes = compare("open", want, opened)
        names = listed_modules(opened)
        # a package whose manifest does not load has no modules: its record is the same whatever they hold
        if names:
            missing = [f for f in files if f not in names]
            if missing:
                notes.append(f"`open` does not list the modules {missing[:3]}")
            try:
                for f, text, label in edits_of(full, [f for f in files if f in names]):
                    with open(os.path.join(full, f), "w", encoding="utf-8", newline="") as h:
                        h.write(text)
                    notes += compare(label, batch(pkg), d.ask({"op": "edit", "file": f, "text": text}))
            finally:
                for f, text in texts.items():
                    with open(os.path.join(full, f), "w", encoding="utf-8", newline="") as h:
                        h.write(text)
            # 3. a module added on disk and removed again, each followed by an edit (D-1749)
            first = next((f for f in files if f in names), None)
            added = os.path.join(full, "src", "daemoncheckadded.ft")
            if structural and first is not None and os.path.isdir(os.path.join(full, "src")) and not os.path.exists(added):
                try:
                    with open(added, "w", encoding="utf-8", newline="") as h:
                        h.write("export func daemonCheckAdded() Int {\n  return daemonCheckUndeclared\n}\n")
                    with open(os.path.join(full, first), "w", encoding="utf-8", newline="") as h:
                        h.write(texts[first] + "\n")
                    notes += compare("a module added on disk, then an edit", batch(pkg), d.ask({"op": "edit", "file": first, "text": texts[first] + "\n"}))
                    os.remove(added)
                    with open(os.path.join(full, first), "w", encoding="utf-8", newline="") as h:
                        h.write(texts[first])
                    notes += compare("the module removed on disk, then an edit", batch(pkg), d.ask({"op": "edit", "file": first, "text": texts[first]}))
                finally:
                    if os.path.exists(added):
                        os.remove(added)
                    with open(os.path.join(full, first), "w", encoding="utf-8", newline="") as h:
                        h.write(texts[first])
            # 4. held texts outlive a reopen (D-1922)
            if structural and first is not None:
                notes += held_scenarios(d, pkg, texts, [f for f in files if f in names])
        # 4. a line that is not UTF-8 (D-1744)
        bad = d.ask(b"\xff\xfe\n")
        if bad.get("ok") is not False or "UTF-8" not in bad.get("error", ""):
            notes.append(f"a line that is not UTF-8: {json.dumps(bad)[:300]}")
        verify = d.ask({"op": "verify"})
        if not verify.get("ok") or verify.get("differences"):
            notes.append(f"verify: {json.dumps(verify)[:400]}")
        return ("failed" if notes else "equal:" + mode), notes
    finally:
        d.close()


def main(argv):
    ap = argparse.ArgumentParser()
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--jobs", type=int, default=max(2, min(8, (os.cpu_count() or 4) // 4)))
    ap.add_argument("--only", default="")
    a = ap.parse_args(argv)
    for b in (FORTISC, FORTISD):
        if not os.path.exists(b):
            print(f"daemon check: {b} is not built (cd compiler && cargo build --release)")
            return 1
    todo = [p for p in packages() if a.only in p]
    structural = set(todo[::10])
    shutil.rmtree(SCRATCH, ignore_errors=True)
    lock = threading.Lock()
    free = []
    for i in range(a.jobs):
        work = os.path.join(SCRATCH, f"w{i}")
        for tree in TREES:
            shutil.copytree(os.path.join(ROOT, tree), os.path.join(work, tree), ignore=shutil.ignore_patterns("build", "target"))
        free.append(work)

    def run(pkg):
        with lock:
            work = free.pop()
        try:
            return pkg, *check_package(pkg, work, pkg in structural)
        except subprocess.TimeoutExpired as e:
            return pkg, "failed", [f"timed out after {e.timeout} s: {' '.join(map(str, e.cmd))[:200]}"]
        except (RuntimeError, OSError, ValueError) as e:
            return pkg, "failed", [f"{type(e).__name__}: {e}"[:400]]
        finally:
            with lock:
                free.append(work)

    results = {}
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        for pkg, verdict, notes in pool.map(run, todo):
            verdict, _, mode = verdict.partition(":")
            results[pkg] = {"verdict": verdict, "notes": notes, "mode": mode}
            if verdict == "failed":
                print(f"FAIL {pkg}")
                for n in notes:
                    print("  " + n)
    shutil.rmtree(SCRATCH, ignore_errors=True)
    count = {v: sum(1 for r in results.values() if r["verdict"] == v) for v in ("equal", "refused", "failed")}
    if a.json:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        with open(os.path.join(ROOT, "build", "daemon.json"), "w", encoding="utf-8", newline="") as h:
            json.dump({"counts": count, "packages": results}, h, indent=1, sort_keys=True)
    modes = {m: sum(1 for r in results.values() if r["verdict"] == "equal" and r["mode"] == m) for m in ("incremental", "batch")}
    print(f"daemon check: {len(results)} packages: {count['equal']} equal at open, after each edit and in verify "
          f"({modes['incremental']} answered by the queries, {modes['batch']} by the batch check); "
          f"{count['refused']} refused for the Dependency injection kit; {count['failed']} failed: " + ("OK" if not count["failed"] else "FAILED"))
    return 0 if not count["failed"] else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
