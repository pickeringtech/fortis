"""v0.9 R9, R13: `fortis lsp` publishes exactly the batch check's records, its quick fixes apply the records'
corrections, its formatting is `fortis fmt`'s and its outline `fortis view --decls`'s (PROG-AGT-01).

`python3 -I conformance/tools/lsp_check.py [--json] [--sample N]` drives `fortisc lsp` through one scripted LSP 3.17 session,
with a client written here over the server's standard input and output (UTF-16 positions), and compares each answer
with the batch command that defines it:

1. **Packages at open**: one module of every package of conformance/packages, the showcases, examples/apps and the
   acceptance applications is opened. The records the server then publishes over every file (each
   diagnostic carries its record as `data`) are `fortisc check --format json DIR`'s, as a multiset, except that the
   open module shows `fortisc check --format json FILE`'s (`shown_for`, D-1742), and beside them the `E-DOC` records
   `fortisc doc --model --private DIR` gives for it (X-1411); closing the module clears them all.
2. **Files at open**: each .ft file of conformance/corpus, conformance/corrections, examples and examples/showcase,
   and every tenth of conformance/programs, opened alone, shows `fortisc check --format json FILE`'s records and the
   `E-DOC` records of `fortisc doc --model --private FILE`.
3. **Edits**: in a copy of conformance/packages under build/lsp-check, scripted edits of an open module's buffer (a
   name that is not declared, a syntax error, the text restored), of a dependency's module open beside it, and a
   module added and removed on disk, each compared with the batch check of the copy with those texts saved. The
   server never writes a buffer.
4. **Quick fixes**: for every published record with a correction, the code action at its range applies exactly the
   record's edits (LSP's UTF-16 positions against the record's character columns); for each conformance/corrections
   fixture, applying its one record's fix leaves the file with no records.
5. **Formatting**: each file of 2 is formatted as `fortisc fmt FILE` prints it, or refused with `fmt`'s reason.
6. **Outline**: each file of 2's document symbols are `fortisc view --decls --json`'s declarations, members under
   their owner.
7. **Lifecycle**: `shutdown` then `exit` ends the server with status 0.
8. **Modules the package check does not judge** (D-1742, D-1743), in a scratch package under build/lsp-check: an open
   module beside a sibling that does not parse, and beside one with a name error, shows `fortisc check FILE`'s
   records, never nothing; an unsaved new module, and a module importing it, show the batch check with it saved; a
   buffer whose file is deleted on disk is still checked; a module of a package whose manifest does not load says it
   is not checked.
9. **Malformed input** (D-1744): a session sent a header that is not UTF-8, a length that is not one, a body that is not
   UTF-8 and a body that is not JSON answers each with a parse error, then `shutdown` and `exit` with status 0.
11. **Hover** (X-1411): over the name of every entry of conformance/doc/drift's modules, hover shows the entry's head in
   a `fortis` block, its card's authority row when it has a card, and its documentation's first line, as `fortisc doc
   --model --private` gives them; over a local binding, nothing.
10. **The editors' own clients** (X-1369): the Visual Studio Code extension, run by Node (editors/vscode/test.js), and the
   configuration for Neovim 0.11 or later (editors/vim/test.lua) show a diagnostic, apply its quick fix and format, against this
   server. Each is left out, and says so, where its program is not installed.

`--sample N` (the quick tier) opens every Nth package and file, and edits every Nth of the edited packages; the three
named in EDITED, the dependency edit and the conformance/corrections fixtures are always run.
"""
import collections
import concurrent.futures
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import hostcmd  # noqa: E402  (the host's executable name and a pipe read under a deadline; D-2218, D-2219)
FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))
WORK = os.path.join(ROOT, "build", "lsp-check")
# a request's deadline: generous, because the gate runs beside other steps on a loaded machine
DEADLINE = 300
# the packages whose modules are edited in the copy: one with dependencies, one with an architecture record, one with
# lint settings; then every fifteenth of the rest
EDITED = ["acme.app", "architecture.application-adapter", "t6.lint.strict"]
BROKEN_NAME = "\nfunc lspCheckEdit() Int {\n  return lspCheckUndeclared\n}\n"
BROKEN_SYNTAX = "\nfunc (\n"
BARRIER_URI = "file:///fortis-lsp-check/barrier.ft"


# ---- positions and edits -----------------------------------------------------------------------------------------

def utf16_units(s):
    return len(s.encode("utf-16-le")) // 2


def char_index(line, units):
    """The character index in `line` of a UTF-16 offset (inside a character: that character's start)."""
    n = 0
    for i, c in enumerate(line):
        w = utf16_units(c)
        if n + w > units:
            return i
        n += w
    return len(line)


def lsp_offset(text, pos):
    """The character offset in `text` of an LSP position (UTF-16)."""
    lines = text.split("\n")
    if pos["line"] >= len(lines):
        return len(text)
    start = sum(len(l) + 1 for l in lines[:pos["line"]])
    return start + char_index(lines[pos["line"]], pos["character"])


def apply_lsp_edits(text, edits):
    """A text with LSP TextEdits applied (non-overlapping, as LSP requires)."""
    spans = sorted(((lsp_offset(text, e["range"]["start"]), lsp_offset(text, e["range"]["end"]), e["newText"]) for e in edits), reverse=True)
    for a, b, new in spans:
        text = text[:a] + new + text[b:]
    return text


def apply_record_edits(text, edits):
    """A text with a record's correction edits applied: 1-based lines, 1-based columns counting characters, the end
    exclusive."""
    lines = text.split("\n")
    starts = [0]
    for l in lines:
        starts.append(starts[-1] + len(l) + 1)

    def at(line, col):
        if line - 1 >= len(lines):
            return len(text)
        return starts[line - 1] + min(col - 1, len(lines[line - 1]))
    spans = sorted(((at(e["line"], e["column"]), at(e["end_line"], e["end_column"]), e["replacement"]) for e in edits), reverse=True)
    for a, b, new in spans:
        text = text[:a] + new + text[b:]
    return text


def named(path):
    """A file of the checkout as a failure names it: relative to the checkout, written with `/` on every host as the
    records name it (D-2200)."""
    return os.path.relpath(path, ROOT).replace(os.sep, "/")


def record_path(file):
    """The absolute file a record names: relative to the repository, or absolute."""
    return os.path.normpath(file if os.path.isabs(file) else os.path.join(ROOT, file))


def canonical(record):
    return json.dumps(record, sort_keys=True, ensure_ascii=False)


def shown_for(package, opened):
    """What the server shows for one package's check with modules of it open (D-1742), by file: the package check's
    records (`package`, `fortisc check DIR`'s), except that each open module (`opened`, its path to `fortisc check
    FILE`'s records) shows its own check's records that name it or that the package check does not give (a
    fallback's), and the others once on the file they name."""
    by_file = collections.defaultdict(list)
    for r in package:
        by_file[record_path(r["file"])].append(canonical(r))
    given = {canonical(r) for r in package}
    for path in opened:
        by_file.pop(os.path.normpath(path), None)
    for path, records in opened.items():
        path = os.path.normpath(path)
        mine = []
        for r in records:
            line, f = canonical(r), record_path(r["file"])
            if f == path or line not in given:
                mine.append(line)
            elif line not in by_file[f]:
                by_file[f].append(line)
        by_file[path] = mine
    return by_file


def merged_shown(*views):
    """What the server shows for several checks (`shown_for`'s views, in check order), as a multiset of canonical
    lines: each file's lines from the first view that has them, then those later views add."""
    out = collections.Counter()
    seen = {}
    for view in views:
        for f, lines in view.items():
            before = seen.setdefault(f, set())
            kept = [l for l in lines if l not in before]
            out.update(kept)
            before.update(kept)
    return out


# ---- the client --------------------------------------------------------------------------------------------------

class Failure(Exception):
    pass


def parse_frame(buf):
    """(message, rest) when `buf` begins with a whole frame, else (None, buf)."""
    end = buf.find(b"\r\n\r\n")
    if end < 0:
        return None, buf
    length = None
    for header in bytes(buf[:end]).decode("ascii").split("\r\n"):
        name, _, value = header.partition(":")
        if name.strip().lower() == "content-length":
            length = int(value.strip())
    if length is None:
        raise Failure(f"a frame without Content-Length: {bytes(buf[:end])!r}")
    if len(buf) < end + 4 + length:
        return None, buf
    body = bytes(buf[end + 4:end + 4 + length])
    return json.loads(body.decode("utf-8")), buf[end + 4 + length:]


def frame(message):
    body = json.dumps(message, ensure_ascii=False).encode("utf-8")
    return b"Content-Length: %d\r\n\r\n" % len(body) + body


class Client:
    """A scripted LSP client of one server process."""

    def __init__(self, log):
        self.log = open(log, "wb")
        self.proc = subprocess.Popen([FORTISC, "lsp"], cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log)
        self.reader = hostcmd.Reader(self.proc.stdout)
        self.buf = bytearray()
        self.next_id = 0
        self.shown = {}
        self.logged = []

    def send(self, message):
        self.proc.stdin.write(frame(message))
        self.proc.stdin.flush()

    def notify(self, method, params):
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def read(self, deadline):
        while True:
            m, self.buf = parse_frame(self.buf)
            if m is not None:
                return m
            left = deadline - time.time()
            if left <= 0:
                # what the server's threads are doing tells a hang from slow work, as the MCP check's does
                alive = self.proc.poll() is None
                raise Failure(f"no message from the server within {DEADLINE} s (alive: {alive})"
                              + (f"; its threads (name, state, CPU, waiting in): {'; '.join(hostcmd.threads(self.proc.pid))}" if alive else ""))
            chunk = self.reader.read(left)
            if chunk is None:
                continue
            if not chunk:
                raise Failure(f"the server closed its output (status {self.proc.poll()})")
            self.buf += chunk

    def request(self, method, params):
        self.next_id += 1
        rid = self.next_id
        self.send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        deadline = time.time() + DEADLINE
        while True:
            m = self.read(deadline)
            if m.get("method") == "textDocument/publishDiagnostics":
                self.shown[m["params"]["uri"]] = m["params"]["diagnostics"]
            elif m.get("method") == "window/logMessage":
                self.logged.append(m["params"]["message"])
            elif m.get("id") == rid and "method" not in m:
                return m
            elif "method" in m and "id" in m:
                raise Failure(f"the server sent a request: {m}")

    def barrier(self):
        """Every change sent so far is checked and published once a request is answered."""
        r = self.request("textDocument/documentSymbol", {"textDocument": {"uri": BARRIER_URI}})
        if r.get("error", {}).get("code") != -32602:
            raise Failure(f"the barrier request was answered unexpectedly: {r}")

    def records(self):
        """The records shown, as a multiset; a document the server does not check shows why, with no record (D-1743)."""
        return collections.Counter(canonical(d["data"]) for ds in self.shown.values() for d in ds if "data" in d)

    def open(self, path, text, version=1):
        self.notify("textDocument/didOpen", {"textDocument": {"uri": uri(path), "languageId": "fortis", "version": version, "text": text}})

    def change(self, path, version, text):
        self.notify("textDocument/didChange", {"textDocument": {"uri": uri(path), "version": version}, "contentChanges": [{"text": text}]})

    def close(self, path):
        self.notify("textDocument/didClose", {"textDocument": {"uri": uri(path)}})

    def stop(self):
        r = self.request("shutdown", None)
        self.notify("exit", None)
        self.proc.stdin.close()
        try:
            status = self.proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
            status = None
        self.log.close()
        return r, status


def uri(path):
    return Path(path).as_uri()


# ---- the batch commands ------------------------------------------------------------------------------------------

def batch(args):
    r = subprocess.run([FORTISC] + args, cwd=ROOT, capture_output=True, text=True, timeout=DEADLINE, encoding="utf-8")
    return r.returncode, r.stdout, r.stderr


def batch_records(target):
    status, out, err = batch(["check", "--format", "json", target])
    if status not in (0, 1):
        raise Failure(f"fortisc check {target}: exit {status}: {err[-300:]}")
    return [json.loads(l) for l in out.splitlines() if l.startswith("{")]


def doc_records(target, file):
    """The `E-DOC` records `fortisc doc --model --private TARGET` gives for `file`: what the server publishes beside the
    check's for an open module (X-1411). None when the target does not check, as the server shows none then."""
    if file is None:
        return []
    status, out, _ = batch(["doc", "--model", "--private", target])
    if status != 0:
        return []
    records = [json.loads(l) for l in out.splitlines() if l.startswith("{")]
    return [r for r in records if "kind" not in r and record_path(r["file"]) == os.path.normpath(file)]


def parallel(fn, items):
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(2, min(8, os.cpu_count() or 2))) as pool:
        return dict(zip(items, pool.map(fn, items)))


# ---- what is checked ---------------------------------------------------------------------------------------------

def packages():
    out = sorted(os.path.join(ROOT, "conformance", "packages", d) for d in os.listdir(os.path.join(ROOT, "conformance", "packages"))
                 if os.path.isfile(os.path.join(ROOT, "conformance", "packages", d, "project.yaml")))
    for base in ("examples/showcase", "examples/apps"):
        for dirpath, dirs, files in os.walk(os.path.join(ROOT, base)):
            dirs.sort()
            if "project.yaml" in files:
                out.append(dirpath)
                dirs[:] = []
    out += [os.path.join(ROOT, p) for p in ("acceptance/a", "acceptance/a2")]
    return out


def first_module(pkg):
    for sub in ("src", "tests"):
        found = []
        for dirpath, dirs, files in os.walk(os.path.join(pkg, sub)):
            dirs.sort()
            found += sorted(os.path.join(dirpath, f) for f in files if f.endswith(".ft"))
        if found:
            return sorted(found)[0]
    return None


def standalone_files():
    out = []
    for d in ("conformance/corpus", "conformance/corrections", "examples", "examples/showcase"):
        out += sorted(os.path.join(ROOT, d, f) for f in os.listdir(os.path.join(ROOT, d)) if f.endswith(".ft"))
    programs = sorted(f for f in os.listdir(os.path.join(ROOT, "conformance", "programs")) if f.endswith(".ft"))
    out += [os.path.join(ROOT, "conformance", "programs", f) for f in programs[::10]]
    return out


def read(path):
    return open(path, encoding="utf-8").read()


def show(counter):
    return [l[:240] for l in sorted(counter.elements())][:6]


def compare(failures, what, got, want):
    if got != want:
        failures.append({"what": what, "server_only": show(got - want), "batch_only": show(want - got)})
        return False
    return True


def check_quick_fixes(c, failures, counts, path):
    """Each record shown for the open file `path` with a correction: its action applies exactly its edits."""
    for d in list(c.shown.get(uri(path), [])):
        rec = d.get("data", {})
        if "correction" not in rec:
            continue
        counts["quick fixes"] += 1
        r = c.request("textDocument/codeAction", {"textDocument": {"uri": uri(path)}, "range": d["range"], "context": {"diagnostics": [d]}})
        actions = [a for a in r.get("result") or [] if a["diagnostics"][0]["data"] == rec]
        if len(actions) != 1:
            failures.append({"what": f"quick fix {named(path)}:{rec['line']} {rec['code']}", "actions": len(actions)})
            continue
        changes = actions[0]["edit"]["changes"]
        by_file = collections.defaultdict(list)
        for e in rec["correction"]["edits"]:
            by_file[record_path(e["file"])].append(e)
        for f, edits in by_file.items():
            text = read(f)
            want = apply_record_edits(text, edits)
            got = apply_lsp_edits(text, changes.get(uri(f), []))
            if got != want:
                failures.append({"what": f"quick fix {named(path)}:{rec['line']} {rec['code']} edits {named(f)}", "server": got[:300], "record": want[:300]})


def outline_of(symbols, parent=None):
    out = []
    for s in symbols:
        sel = s["selectionRange"]["start"]
        out.append((s["name"], sel["line"] + 1, sel["character"], parent))
        out += outline_of(s.get("children", []), s["name"])
    return out


SCRATCH_MANIFEST = "schema: fortis.project/v1\nname: probe\nversion: 0.1.0\nentry: app\nexports: []\ndependencies:\n  fortis: \"1.0\"\n"
SCRATCH_APP = "import fortis.host { Console }\nimport probe.lib { double }\n\nfunc main(console: Console) {\n  console.print(\"${double(200)}\")\n}\n"
SCRATCH_LIB = "export func double(x: Int<0..100>) Int => x * 2\n"


def saved(pkg, texts, opened):
    """The batch check of `pkg` with `texts` (path to text, or None to remove) saved, as `shown_for` with `opened`
    open; the files are restored afterwards."""
    before = {p: (read(p) if os.path.exists(p) else None) for p in texts}
    try:
        for p, t in texts.items():
            if t is None:
                if os.path.exists(p):
                    os.remove(p)
            else:
                with open(p, "w", encoding="utf-8", newline="") as out:
                    out.write(t)
        return merged_shown(shown_for(batch_records(pkg), {m: batch_records(m) for m in opened}))
    finally:
        for p, t in before.items():
            if t is None:
                if os.path.exists(p):
                    os.remove(p)
            else:
                with open(p, "w", encoding="utf-8", newline="") as out:
                    out.write(t)


def unjudged(c, failures, counts):
    """Section 8 (D-1742, D-1743), in a scratch package."""
    pkg = os.path.join(WORK, "unjudged")
    shutil.rmtree(pkg, ignore_errors=True)
    os.makedirs(os.path.join(pkg, "src"))
    app, lib, fresh = (os.path.join(pkg, "src", f) for f in ("app.ft", "lib.ft", "fresh.ft"))
    for p, t in ((os.path.join(pkg, "project.yaml"), SCRATCH_MANIFEST), (app, SCRATCH_APP), (lib, SCRATCH_LIB)):
        with open(p, "w", encoding="utf-8", newline="") as out:
            out.write(t)

    def judge(what, expected, never_blank=()):
        counts["unjudged"] += 1
        ok = compare(failures, what, c.records(), expected)
        for p in never_blank:
            if not c.shown.get(uri(p)):
                failures.append({"what": f"{what}: {os.path.basename(p)} is shown nothing"})
                ok = False
        if ok:
            counts["unjudged equal"] += 1

    c.open(app, SCRATCH_APP)
    c.barrier()
    judge("an open module, its package clean but for it", saved(pkg, {}, [app]), [app])
    # a sibling that does not parse, saved: the open module is not name-checked
    unparsed = SCRATCH_LIB + "export func oops() Int => \n"
    with open(lib, "w", encoding="utf-8", newline="") as out:
        out.write(unparsed)
    c.notify("workspace/didChangeWatchedFiles", {"changes": [{"uri": uri(lib), "type": 2}]})
    c.barrier()
    judge("an open module beside a sibling that does not parse", saved(pkg, {}, [app]), [app])
    # a sibling with a name error: the open module is still type-checked
    with open(lib, "w", encoding="utf-8", newline="") as out:
        out.write("import probe.nothere { zed }\n" + SCRATCH_LIB)
    c.notify("workspace/didChangeWatchedFiles", {"changes": [{"uri": uri(lib), "type": 2}]})
    c.barrier()
    judge("an open module beside a sibling with a name error", saved(pkg, {}, [app]), [app])
    with open(lib, "w", encoding="utf-8", newline="") as out:
        out.write(SCRATCH_LIB)
    c.notify("workspace/didChangeWatchedFiles", {"changes": [{"uri": uri(lib), "type": 2}]})
    # an unsaved new module, imported by the open module
    fresh_text = "export func triple(x: Int) Int => x * 3\nfunc bad() Int => missing(1)\n"
    app_text = SCRATCH_APP.replace("import probe.lib { double }", "import probe.lib { double }\nimport probe.fresh { triple }")
    c.open(fresh, fresh_text)
    c.change(app, 2, app_text)
    c.barrier()
    judge("an unsaved new module and a module importing it", saved(pkg, {fresh: fresh_text, app: app_text}, [app, fresh]), [app, fresh])
    if os.path.exists(fresh) or read(app) != SCRATCH_APP:
        failures.append({"what": "the server wrote a buffer of the scratch package"})
    c.close(fresh)
    c.change(app, 3, SCRATCH_APP)
    # a buffer whose file is deleted on disk
    lib_text = SCRATCH_LIB + "func oops() Int => missing(1)\n"
    c.open(lib, lib_text)
    os.remove(lib)
    c.notify("workspace/didChangeWatchedFiles", {"changes": [{"uri": uri(lib), "type": 3}]})
    c.barrier()
    judge("a buffer whose file is deleted on disk", saved(pkg, {lib: lib_text}, [app, lib]), [app, lib])
    c.close(lib)
    with open(lib, "w", encoding="utf-8", newline="") as out:
        out.write(SCRATCH_LIB)
    c.close(app)
    c.barrier()
    # a module of a package whose manifest does not load: it says it is not checked
    with open(os.path.join(pkg, "project.yaml"), "w", encoding="utf-8", newline="") as out:
        out.write("name: probe\n")
    c.open(app, SCRATCH_APP)
    c.barrier()
    counts["unjudged"] += 1
    shown = c.shown.get(uri(app), [])
    if shown and "data" not in shown[0] and "not checked" in shown[0]["message"]:
        counts["unjudged equal"] += 1
    else:
        failures.append({"what": "a module of a package whose manifest does not load says it is not checked", "shown": shown[:2]})
    c.close(app)
    c.barrier()
    if c.records():
        failures.append({"what": "closing the scratch package left records shown", "left": show(c.records())})


def hover(c, failures, counts):
    """Section 11 (X-1411): hover over each entry's name shows its head, its card and its documentation's first line, as
    `fortisc doc --model --private` gives them; over a local binding, nothing."""
    case = os.path.join("conformance", "doc", "drift")
    status, out, err = batch(["doc", "--model", "--private", case])
    if status != 0:
        failures.append({"what": "fortisc doc --model --private on the hover case", "status": status, "error": err[-300:]})
        return
    entries = [json.loads(l) for l in out.splitlines() if '"kind":"doc-entry"' in l]
    for file in sorted({e["file"] for e in entries}):
        path = os.path.join(ROOT, file)
        text = read(path)
        c.open(path, text)
        c.barrier()
        for e in (e for e in entries if e["file"] == file):
            line = text.split("\n")[e["line"] - 1]
            r = c.request("textDocument/hover", {"textDocument": {"uri": uri(path)}, "position": {"line": e["line"] - 1, "character": utf16_units(line[:e["column"] - 1])}})
            value = ((r.get("result") or {}).get("contents") or {}).get("value", "")
            want = [f"```fortis\n{e['head']}\n```"]
            if e["card"]:
                want.append("**authority** ")
            if e["doc"] and e["doc"]["text"].split("\n")[0].strip() and not e["doc"]["text"].startswith("```"):
                want.append(e["doc"]["text"].split("\n")[0])
            if all(w in value for w in want) and value.startswith(want[0]):
                counts["hovers equal"] += 1
            else:
                failures.append({"what": f"hover over {e['declaration']}", "server": value[:300], "want": want})
        # a local binding: `let first = ...` in cheapestLine
        lines = text.split("\n")
        at = next((i for i, l in enumerate(lines) if "let first = " in l), None)
        if at is not None:
            r = c.request("textDocument/hover", {"textDocument": {"uri": uri(path)}, "position": {"line": at, "character": lines[at].index("first") + 1}})
            if r.get("result") is not None:
                failures.append({"what": "hover over a local binding shows something", "server": str(r)[:300]})
            else:
                counts["hovers over a local binding, empty"] += 1
        c.close(path)
        c.barrier()


def malformed(failures, counts):
    """Section 9 (D-1744): broken frames and bodies, each answered with a parse error; the session goes on."""
    proc = subprocess.Popen([FORTISC, "lsp"], cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    body = b'{"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///x\xff.ft"}}}'
    data = frame({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"processId": None, "rootUri": None, "capabilities": {}}})
    data += b"Content-Length: 5\xff\r\n\r\n{oops"
    data += b"Content-Length: many\r\n\r\n{}"
    data += b"Content-Length: %d\r\n\r\n" % len(body) + body
    data += frame({"jsonrpc": "2.0", "id": 3, "method": "textDocument/references", "params": {}})
    data += b"Content-Length: 5\r\n\r\n{oops"
    data += frame({"jsonrpc": "2.0", "id": 4, "method": "shutdown"}) + frame({"jsonrpc": "2.0", "method": "exit"})
    try:
        out, _ = proc.communicate(data, timeout=DEADLINE)
    except subprocess.TimeoutExpired:
        proc.kill()
        out, _ = proc.communicate()
        failures.append({"what": "malformed input: the server did not end"})
        return
    messages, buf = [], bytearray(out)
    while True:
        m, buf = parse_frame(buf)
        if m is None:
            break
        messages.append(m)
    errors = [m.get("error", {}).get("code") for m in messages if "error" in m]
    counts["malformed sessions"] += 1
    if errors == [-32700, -32700, -32700, -32601, -32700] and proc.returncode == 0 and any(m.get("id") == 4 and m.get("result", 0) is None for m in messages):
        counts["malformed sessions answered"] += 1
    else:
        failures.append({"what": "malformed input is answered and the session goes on", "errors": errors, "status": proc.returncode})


def editors(failures, counts):
    """Section 10: each editor's client, where its program is."""
    folder = os.path.join(WORK, "editors")
    shutil.rmtree(folder, ignore_errors=True)
    os.makedirs(folder)
    at = lambda *parts: os.path.join(ROOT, "editors", *parts)                    # noqa: E731
    has = lambda program, feature: subprocess.run([program, "--headless", "--clean", "+if !has('%s') | cquit | endif" % feature, "+qall"],        # noqa: E731
                                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=DEADLINE).returncode == 0
    node, nvim = shutil.which("node"), shutil.which("nvim")
    env = dict(os.environ, FORTIS_TEST_COMMAND=FORTISC, FORTIS_TEST_FOLDER=folder, **{f"XDG_{k}_HOME": os.path.join(folder, k.lower()) for k in ("CONFIG", "DATA", "STATE", "CACHE")})
    for name, command in (("the Visual Studio Code extension", node and [node, at("vscode", "test.js"), FORTISC, folder]),
                          ("Neovim", nvim and has(nvim, "nvim-0.11") and [nvim, "--headless", "--clean", "-i", "NONE", "-n", "-u", at("vim", "test.lua")])):
        if not command:
            print(f"{name}: left out, its program is not installed")
            continue
        r = subprocess.run(command, cwd=folder, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace", timeout=2 * DEADLINE)
        counts["editors' clients"] += 1
        if r.returncode:
            failures.append({"what": name, "status": r.returncode, "said": r.stdout[-1000:]})


def main(argv):
    started = time.time()
    sample = int(argv[argv.index("--sample") + 1]) if "--sample" in argv else 1
    if not os.path.exists(FORTISC):
        print("lsp check: build the production tools first (cargo build --release)")
        return 1
    os.makedirs(WORK, exist_ok=True)
    failures, counts, phases = [], collections.Counter(), {}
    mark = [time.time()]

    def phase(name):
        now = time.time()
        phases[name] = round(now - mark[0], 1)
        mark[0] = now
    c = Client(os.path.join(WORK, "server.log"))
    try:
        init = c.request("initialize", {"processId": os.getpid(), "rootUri": None, "capabilities": {"general": {"positionEncodings": ["utf-16"]}}})
        caps = init["result"]["capabilities"]
        if caps.get("positionEncoding") != "utf-16" or caps.get("textDocumentSync", {}).get("change") != 1:
            failures.append({"what": "initialize", "capabilities": caps})
        # hover (a declaration's card, X-1411; a coerced parameter, LR 8.5, X-1413) and the definition of a coerced
        # parameter; references and renaming are not served
        for served in ("hoverProvider", "definitionProvider"):
            if caps.get(served) is not True:
                failures.append({"what": f"initialize does not offer {served}, which a coerced parameter has (LR 8.5)"})
        for absent in ("referencesProvider", "renameProvider"):
            if absent in caps:
                failures.append({"what": f"initialize offers {absent}, which is not served (Q3)"})
        c.notify("initialized", {})

        # 1. packages at open
        pkgs = packages()[::sample]
        want = parallel(batch_records, pkgs)
        modules = {p: first_module(p) for p in pkgs}
        want_module = parallel(batch_records, [m for m in modules.values() if m is not None])
        # the documentation's records of the open module, beside its check's (X-1411)
        want_doc = parallel(lambda p: doc_records(p, modules[p]), pkgs)
        for pkg in pkgs:
            module = modules[pkg]
            if module is None:
                counts["packages without a module"] += 1
                continue
            counts["packages"] += 1
            c.open(module, read(module))
            c.barrier()
            if compare(failures, f"package {named(pkg)}", c.records(), merged_shown(shown_for(want[pkg], {module: want_module[module] + want_doc[pkg]}))):
                counts["packages equal"] += 1
            for d in (d for ds in c.shown.values() for d in ds):
                if "data" not in d:
                    if "not checked" not in d.get("message", "") or c.shown.get(uri(module)) is None or d not in c.shown[uri(module)]:
                        failures.append({"what": f"a diagnostic of {named(pkg)} with no record", "diagnostic": d})
                    counts["modules not checked, saying so"] += 1
                    continue
                if d["severity"] != (2 if d["data"]["severity"] == "warning" else 1) or d["code"] != d["data"]["code"]:
                    failures.append({"what": f"diagnostic of {named(pkg)}", "diagnostic": d})
            check_quick_fixes(c, failures, counts, module)
            c.close(module)
            c.barrier()
            if c.records() or any(ds for ds in c.shown.values()):
                failures.append({"what": f"closing {named(module)} left diagnostics shown", "left": show(c.records())})

        phase("packages at open")
        # 2, 4, 5, 6. files at open
        files = standalone_files()
        files = [f for i, f in enumerate(files) if i % sample == 0 or os.sep + "corrections" + os.sep in f]
        want = parallel(batch_records, files)
        want_doc = parallel(lambda f: doc_records(f, f), files)
        fmt = parallel(lambda f: batch(["fmt", f]), files)
        decls = parallel(lambda f: batch(["view", "--decls", "--json", f]), files)
        for f in files:
            name = named(f)
            text = read(f)
            counts["files"] += 1
            c.open(f, text)
            c.barrier()
            if compare(failures, f"file {name}", c.records(), collections.Counter(canonical(r) for r in want[f] + want_doc[f])):
                counts["files equal"] += 1
            check_quick_fixes(c, failures, counts, f)
            # formatting
            r = c.request("textDocument/formatting", {"textDocument": {"uri": uri(f)}, "options": {"tabSize": 2, "insertSpaces": True}})
            status, out, err = fmt[f]
            if status == 0:
                got = apply_lsp_edits(text, r.get("result") or []) if "result" in r else None
                if got != out:
                    failures.append({"what": f"formatting {name}", "server": (got or str(r))[:300], "fmt": out[:300]})
                else:
                    counts["formatted"] += 1
            else:
                message = r.get("error", {}).get("message", "")
                if r.get("error", {}).get("code") != -32803 or message != err.strip().splitlines()[-1]:
                    failures.append({"what": f"formatting {name} is refused as fmt refuses it", "server": str(r)[:300], "fmt": err[-300:]})
                else:
                    counts["formatting refused as fmt refuses"] += 1
            # the outline
            r = c.request("textDocument/documentSymbol", {"textDocument": {"uri": uri(f)}})
            lines = text.split("\n")
            got = sorted((n, l, char_index(lines[l - 1], u) + 1, p) for n, l, u, p in outline_of(r.get("result") or []))
            status, out, _ = decls[f]
            ds = [json.loads(l) for l in out.splitlines() if l.startswith("{")]
            expected = sorted((d["name"], d["line"], d["column"], d["member_of"]) for d in ds if d.get("kind") == "declaration")
            if got != expected:
                failures.append({"what": f"outline {name}", "server_only": sorted(set(got) - set(expected))[:5], "view_only": sorted(set(expected) - set(got))[:5]})
            else:
                counts["outlines equal"] += 1
            c.close(f)
        c.barrier()
        if c.records():
            failures.append({"what": "closing every file left records shown", "left": show(c.records())})

        phase("files at open")
        # 4. a fix applied leaves the corrections fixtures with no records
        for f in sorted(p for p in files if os.sep + "corrections" + os.sep in p):
            text = read(f)
            c.open(f, text)
            c.barrier()
            shown = c.shown.get(uri(f), [])
            if len(shown) != 1 or "correction" not in shown[0]["data"]:
                failures.append({"what": f"{named(f)} shows one record with a correction", "shown": len(shown)})
                c.close(f)
                continue
            r = c.request("textDocument/codeAction", {"textDocument": {"uri": uri(f)}, "range": shown[0]["range"], "context": {"diagnostics": shown}})
            fixed = apply_lsp_edits(text, r["result"][0]["edit"]["changes"].get(uri(f), []))
            c.change(f, 2, fixed)
            c.barrier()
            if c.shown.get(uri(f)):
                failures.append({"what": f"{named(f)} still has records after its quick fix", "left": show(c.records())})
            else:
                counts["quick fixes that leave the file checking"] += 1
            c.close(f)
        c.barrier()

        phase("quick fixes applied")
        # 3. edits, in a copy
        copy = os.path.join(WORK, "packages")
        shutil.rmtree(copy, ignore_errors=True)
        shutil.copytree(os.path.join(ROOT, "conformance", "packages"), copy)
        names = sorted(os.listdir(copy))
        edited = EDITED + [n for n in names[::15 * sample] if n not in EDITED]
        for n in edited:
            pkg = os.path.join(copy, n)
            module = first_module(pkg)
            if module is None:
                continue
            original = read(module)
            c.open(module, original)
            for version, (what, text) in enumerate([("a name that is not declared", original + BROKEN_NAME), ("a syntax error", original + BROKEN_SYNTAX), ("the text restored", original)], start=2):
                c.change(module, version, text)
                c.barrier()
                with open(module, "w", encoding="utf-8", newline="") as out:
                    out.write(text)
                # the documentation's records of the edited module beside its check's, as at open (X-1411)
                expected = merged_shown(shown_for(batch_records(pkg), {module: batch_records(module) + doc_records(pkg, module)}))
                with open(module, "w", encoding="utf-8", newline="") as out:
                    out.write(original)
                counts["edits"] += 1
                if compare(failures, f"edit {n}: {what}", c.records(), expected):
                    counts["edits equal"] += 1
            if read(module) != original:
                failures.append({"what": f"the server wrote {module}"})
            c.close(module)
            c.barrier()
        # a dependency's module edited beside its dependent's, and a module added and removed on disk
        app, billing = os.path.join(copy, "acme.app"), os.path.join(copy, "acme.billing")
        a, d = first_module(app), os.path.join(billing, "src", "money.ft")
        dep = read(d)
        c.open(a, read(a))
        c.open(d, dep)
        c.change(d, 2, dep + BROKEN_NAME)
        c.barrier()
        with open(d, "w", encoding="utf-8", newline="") as out:
            out.write(dep + BROKEN_NAME)
        expected = merged_shown(shown_for(batch_records(app), {a: batch_records(a)}), shown_for(batch_records(billing), {d: batch_records(d)}))
        with open(d, "w", encoding="utf-8", newline="") as out:
            out.write(dep)
        counts["edits"] += 1
        if compare(failures, "edit of a dependency's module beside its dependent's", c.records(), expected):
            counts["edits equal"] += 1
        added = os.path.join(app, "src", "lspcheckadded.ft")
        with open(added, "w", encoding="utf-8", newline="") as out:
            out.write("export func lspCheckAdded() Int {\n  return lspCheckUndeclared\n}\n")
        c.notify("workspace/didChangeWatchedFiles", {"changes": [{"uri": uri(added), "type": 1}]})
        c.barrier()
        with open(d, "w", encoding="utf-8", newline="") as out:
            out.write(dep + BROKEN_NAME)
        expected = merged_shown(shown_for(batch_records(app), {a: batch_records(a)}), shown_for(batch_records(billing), {d: batch_records(d)}))
        with open(d, "w", encoding="utf-8", newline="") as out:
            out.write(dep)
        counts["edits"] += 1
        if compare(failures, "a module added on disk", c.records(), expected):
            counts["edits equal"] += 1
        os.remove(added)
        c.notify("workspace/didChangeWatchedFiles", {"changes": [{"uri": uri(added), "type": 3}]})
        c.close(d)
        c.barrier()
        counts["edits"] += 1
        if compare(failures, "a module removed on disk, the dependency closed", c.records(), merged_shown(shown_for(batch_records(app), {a: batch_records(a)}))):
            counts["edits equal"] += 1
        c.close(a)
        c.barrier()
        if c.records():
            failures.append({"what": "closing the edited packages left records shown", "left": show(c.records())})
        phase("edits")
        # 8. modules the package check does not judge, unsaved modules, deleted files and refusals
        unjudged(c, failures, counts)
        phase("modules the package check does not judge")
        # 11. hover
        hover(c, failures, counts)
        phase("hover")
    except Failure as e:
        failures.append({"what": "the session", "error": str(e)})
    finally:
        if c.proc.poll() is None:
            try:
                r, status = c.stop()
                if r.get("result", "missing") is not None or status != 0:
                    failures.append({"what": "shutdown then exit", "answer": r, "status": status})
            except Failure as e:
                failures.append({"what": "shutdown", "error": str(e)})
                c.proc.kill()
                c.proc.wait()
        else:
            failures.append({"what": "the server ended early", "status": c.proc.returncode})
    try:
        malformed(failures, counts)
    except Failure as e:
        failures.append({"what": "the malformed-input session", "error": str(e)})
    phase("malformed input")
    try:
        editors(failures, counts)
    except (OSError, subprocess.SubprocessError) as e:
        failures.append({"what": "an editor's client", "error": str(e)[:600]})
    phase("the editors' clients")
    for l in c.logged:
        failures.append({"what": "the server logged an internal defect", "message": l[:300]})
    seconds = round(time.time() - started)
    for k in sorted(counts):
        print(f"{k}: {counts[k]}")
    print("seconds: " + ", ".join(f"{k} {v}" for k, v in phases.items()))
    for f in failures[:40]:
        print("FAIL " + json.dumps(f, ensure_ascii=False)[:1200])
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"counts": counts, "failures": failures, "seconds": seconds, "phases": phases, "sample": sample}, open(os.path.join(ROOT, "build", "lsp.json"), "w", encoding="utf-8", newline=""), indent=1)
    print(f"lsp check: {'OK' if not failures else f'FAILED ({len(failures)})'} in {seconds} s")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
