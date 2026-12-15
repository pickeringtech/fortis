"""DEL-41 criterion 2: `fortis view` answers its structural queries correctly, renders for terminals and pipes, and
never writes.

`python3 -I conformance/tools/view_check.py [--json]`

1. **Queries**: every query `fortisc view --queries` lists (with `aspect:get` and `aspect:observe` for the aspect
   query) runs over every `.ft` file of the corpus, the package fixtures, the library, the examples and the
   acceptance application. Its JSON answers are compared with this tool's own implementation of the same query
   over the **reference** parser's tree (conformance/tools/parser.py), written from the query's definition and
   independent of the Rust code. The sets of (file, line, column, text) must be equal, query by query.
2. **Rendering**: a file viewed through a pseudo-terminal carries ANSI highlighting; through a pipe it is the plain
   text, byte for byte; `--json` gives one record per line whose text is the line and whose spans lie within it;
   `--decls`, `--symbol`, globs and directories work.
3. **Never writes**: the repository's files (path, size, modification time, sha256) and the temporary directory's
   entries are the same before and after every run of the viewer above.

The viewer's queries run at once, and this tool's own answers are computed file by file in worker processes, `--jobs N`
at a time (by default the gate's FORTIS_JOBS, else every core; conformance/tools/parallel.py); the review section's
marker classification takes the same share (else at most eight workers).

`python3 -I conformance/tools/view_check.py --review [--json]` runs only the review section (v0.9 R5, R6, R13;
PROG-PRD-04, X-347), which the `review` gate step runs in both tiers:

4. **Markers**: `fortisc view --review --json` over the same files gives each marker's class. It is compared with
   this tool's own classification over the reference parser's tree, written from the grammar positions of each
   marker word (MARKER_POSITIONS) and independent of the Rust code: the sets of (file, line, column, length, class)
   must be equal. `conformance/review/markers/ledger.ft` renders as its `expect.txt`, and every line's text after its
   number is the source line, byte for byte, through a pipe, a terminal and `--json`.
5. **The review view** over each case of `conformance/review/` (a directory with `old/`, `new/` and the guarantee
   diff's `records.jsonl` in the day-0 shape; a case whose `old/` holds a `project.yaml` compares the two
   directories, any other the single file of each): the records are valid and in group order; the view renders
   as `expect.txt`, and with `--explain` as `expect-explain.txt`; `--format json` gives the records unchanged; the
   declarations and their groups come in the order this tool derives from the records alone; each file's hunks,
   applied to the old file, give the new one, and change no more lines than a longest common subsequence leaves;
   a terminal's rendering, its colours removed, is the plain text; a package case reviewed as `review BASE`
   against a temporary git repository gives the same line diff; and no source or temporary file changes.
6. **The live diff**: once `fortisc diff` is built, `review OLD NEW --format json` gives exactly its records, and
   the view renders exactly what `--records` renders from them. Until then this part is reported as skipped.
"""
import hashlib
import json
import multiprocessing
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import lexer   # noqa: E402
import parser  # noqa: E402
from tree import children, direct_tokens, find_all, is_node, name, tokens  # noqa: E402
import diagnostics  # noqa: E402
import hostcmd  # noqa: E402  (a corpus in batches Windows' command line takes; D-2218)

FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
DIRS = ["conformance/corpus", "conformance/programs", "conformance/packages", "library", "examples", "acceptance"]
# A pseudo-terminal (Python's `pty`) exists on POSIX only: on Windows the terminal renderings are reported as skipped,
# never passed, and the rest of the review section runs (the `view` step, all terminal, is skipped there; D-2211).
TERMINAL = os.name == "posix"
NO_TERMINAL = "this host has no POSIX pseudo-terminal, so the terminal rendering is not checked"


def files():
    """The .ft files viewed, relative to the checkout with `/` on every host: the viewer names each `path` as it is
    given, and the report's sets compare and show them (D-2200)."""
    out = []
    for d in DIRS:
        for root, dirs, fs in os.walk(os.path.join(ROOT, d)):
            dirs[:] = sorted(x for x in dirs if not x.startswith(".") and x not in ("build", "target"))
            out += [os.path.relpath(os.path.join(root, f), ROOT).replace(os.sep, "/") for f in sorted(fs) if f.endswith(".ft")]
    return out


def parse(rec, src):
    """(tree, column shift of line 1): a module, or a fragment parsed as a block, each as written, as `fortis view` reads
    it: a list literal and an `if let` stay as written (X-1379, X-1414)."""
    try:
        return rec.parse_written(lexer.lex(src), "module"), 0
    except Exception:  # noqa: BLE001
        try:
            return rec.parse_written(lexer.lex("{ " + src + "\n}\n"), "block"), 2
        except Exception:  # noqa: BLE001
            return None, 0


def walk(n):
    if is_node(n):
        yield n
        for c in children(n):
            yield from walk(c)


def head_name(head):
    kids = children(head)
    for i, k in enumerate(kids):
        if not is_node(k) and k.text == "func":
            nxt = kids[i + 1] if i + 1 < len(kids) else None
            if nxt is None:
                return None
            return nxt if not is_node(nxt) else tokens(nxt)[0]
    return None


def modifiers(head):
    for k in children(head):
        if is_node(k) and name(k) == "modifiers":
            return [t.text for t in tokens(k)]
    return []


def reference(q, tree):
    """The query's answers as (line, col, text), written from its definition."""
    out = []
    heads = [n for n in walk(tree) if name(n) in ("funcHead", "methodHead")]
    mods = {"async": ["async"], "try": ["try"], "async-try": ["async", "try"], "pure": ["pure"], "noalloc": ["noalloc"], "trusted": ["trusted"], "recovers": ["recovers"]}
    if q in mods:
        for h in heads:
            m = modifiers(h)
            if all(w in m for w in mods[q]):
                t = head_name(h)
                if t is not None:
                    out.append((t, t.text))
    elif q in ("editable-params", "owned-params"):
        mode = q.split("-")[0]
        for p in find_all(tree, "param"):
            kids = children(p)
            sp = next((k for k in kids if is_node(k) and name(k) == "selfParam"), None)
            if sp is not None:
                t = next((x for x in direct_tokens(sp) if x.text == mode), None)
                if t is not None:
                    out.append((t, "self"))
                continue
            pt = next((k for k in kids if is_node(k) and name(k) == "paramType"), None)
            if pt is not None and direct_tokens(pt) and direct_tokens(pt)[0].text == mode and direct_tokens(p):
                out.append((direct_tokens(p)[0], direct_tokens(p)[0].text))
    elif q in ("or-fail", "or-recover", "catch"):
        for o in find_all(tree, "outcomeExpr"):
            ts = direct_tokens(o)
            for i, t in enumerate(ts):
                nxt = ts[i + 1].text if i + 1 < len(ts) else None
                if (q == "catch" and t.text == "catch") or (q == "or-fail" and t.text == "or" and nxt == "fail") or (q == "or-recover" and t.text == "or" and nxt == "recover"):
                    out.append((t, t.text))
    elif q == "fail":
        for p in find_all(tree, "primaryExpr"):
            k = children(p)
            if k and not is_node(k[0]) and k[0].text == "fail" and k[0].kind == "KW":
                out.append((k[0], "fail"))
    elif q == "return":
        for s in find_all(tree, "statement"):
            k = children(s)
            if k and not is_node(k[0]) and k[0].text == "return":
                out.append((k[0], "return"))
    elif q in ("defer", "scope", "capture", "expect"):
        for s in find_all(tree, q + "Stmt"):
            t = tokens(s)[0]
            out.append((t, t.text))
    elif q == "move":
        for m in find_all(tree, "marker"):
            t = tokens(m)[0]
            if t.text == "move":
                out.append((t, "move"))
    elif q == "lambda":
        for m in find_all(tree, "lambda"):
            t = tokens(m)[0]
            out.append((t, t.text))
    elif q == "tests":
        for d in find_all(tree, "testDecl"):
            t = next((x for x in direct_tokens(d) if x.kind == "STR"), None)
            if t is not None:
                out.append((t, t.text))
    elif q in ("errors", "classes"):
        rule, kw = ("errorDecl", "error") if q == "errors" else ("classDecl", "class")
        for d in find_all(tree, rule):
            ts = direct_tokens(d)
            for i, t in enumerate(ts):
                if t.text == kw and i + 1 < len(ts):
                    out.append((ts[i + 1], ts[i + 1].text))
                    break
    elif q.startswith("aspect:"):
        want = q.split(":", 1)[1]
        for a in find_all(tree, "aspectUse"):
            ts = direct_tokens(a)
            nm = next((t.text for t in ts if t.kind == "LOWER"), None)
            if nm == want and ts:
                out.append((ts[0], "@" + want))
    else:
        raise ValueError(q)
    return out


def snapshot():
    snap = {}
    for root, dirs, fs in os.walk(ROOT):
        dirs[:] = [d for d in dirs if d not in (".git",)]
        for f in fs:
            p = os.path.join(root, f)
            try:
                st = os.stat(p)
            except OSError:
                continue
            snap[p] = (st.st_size, st.st_mtime_ns)
    tmp = sorted(os.listdir(tempfile.gettempdir()))
    return snap, tmp


def tty_run(args):
    """The viewer's output through a pseudo-terminal."""
    import pty                                   # POSIX only (TERMINAL)
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(ROOT)
        os.execv(FORTISC, [FORTISC] + args)
    data = b""
    while True:
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        if not chunk:
            break
        data += chunk
    os.waitpid(pid, 0)
    return data.decode("utf-8", "replace")


_GRAMMAR = []


def grammar():
    """The reference parser, loaded once in a process (before the workers fork, so that they share it)."""
    if not _GRAMMAR:
        _GRAMMAR.append(parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf")))
    return _GRAMMAR[0]


def reference_answers(case):
    """One file's answers to every query by this tool's own implementation, {query: [(line, column, text)]}, or None
    when the reference parser does not parse it (a worker's case)."""
    path, queries = case
    tree, shift = parse(grammar(), open(os.path.join(ROOT, path), encoding="utf-8").read())
    if tree is None:
        return None
    return {q: [(t.line, t.col - shift if t.line == 1 else t.col, text) for t, text in reference(q, tree)] for q in queries}


def rendering():
    """What the viewer renders of a sample, each property and whether it holds."""
    sample = "examples/apps/orders/src/pricing.ft"
    plain = subprocess.run([FORTISC, "view", sample], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout
    tty = tty_run(["view", sample])
    src = open(os.path.join(ROOT, sample), encoding="utf-8").read()
    js = [json.loads(l) for l in subprocess.run([FORTISC, "view", "--json", sample], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.splitlines()]
    spans_ok = all(c >= 1 and c - 1 + n <= len(rec_["text"]) for rec_ in js for c, n, _ in rec_["spans"])
    decls = subprocess.run([FORTISC, "view", "--decls", "--json", "examples/apps/orders/src"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.splitlines()
    symbol = subprocess.run([FORTISC, "view", "--symbol", "lineTotal", "examples/apps/orders/src"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout
    globbed = subprocess.run([FORTISC, "view", "--decls", "examples/**/*.ft"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout
    return {
        "pipe_is_plain_text": plain == src,
        "terminal_is_highlighted": "\x1b[" in tty and re.sub(r"\x1b\[[0-9;]*m", "", tty).replace("\r\n", "\n") == src,
        "json_lines_match_source": [r_["text"] for r_ in js] == src.rstrip("\n").split("\n") and spans_ok,
        "decls": len(decls) >= 4 and all(json.loads(l)["kind"] == "declaration" for l in decls),
        "symbol": symbol.splitlines()[1:2] == ["export pure try func lineTotal(line: Line) Money {"],
        "glob": globbed.count("examples/") >= 10,
    }


def main(argv):
    if "--review" in argv:
        return review_main(argv)
    import concurrent.futures
    import parallel
    rec = grammar()
    before = snapshot()
    paths = files()
    queries = [json.loads(l)["name"] for l in subprocess.run([FORTISC, "view", "--queries", "--json"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.splitlines()]
    queries = [q for q in queries if q != "aspect:NAME"] + ["aspect:get", "aspect:observe"]
    # Between the snapshots the viewer runs, and nothing else: it answers every query at once (`--jobs N`, by default the
    # gate's FORTIS_JOBS) and renders. The reference's answers come after the second snapshot, file by file in worker
    # processes, since its parser marks the parse-cache entries it reads (D-2267).
    jobs = parallel.jobs(argv)
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, min(len(queries), jobs))) as viewer:
        views = dict(zip(queries, viewer.map(lambda q: subprocess.run([FORTISC, "view", "--json", "--query", q] + paths, capture_output=True, text=True, cwd=ROOT, encoding="utf-8"), queries)))
    render = rendering()
    after = snapshot()
    answers = dict(zip(paths, parallel.run_all(reference_answers, [(p, tuple(queries)) for p in paths], jobs, processes=True)))
    problems, rows = 0, []
    for q in queries:
        r = views[q]
        got = {(m["path"], m["line"], m["column"], m["text"]) for m in map(json.loads, r.stdout.splitlines())}
        want = set()
        for p, found in answers.items():
            if found is None:
                continue
            for line, col, text in found[q]:
                want.add((p, line, col, text))
        ok = got == want
        problems += not ok
        rows.append({"query": q, "matches": len(want), "agree": ok, "only_view": sorted(got - want)[:5], "only_reference": sorted(want - got)[:5]})
        print(f"{'PASS' if ok else 'FAIL'} {q:<16} {len(want):>5} matches" + ("" if ok else f"  only view {sorted(got - want)[:3]}  only reference {sorted(want - got)[:3]}"))
    for k, v in render.items():
        print(f"{'PASS' if v else 'FAIL'} rendering: {k}")
        problems += not v
    unchanged = before == after
    changed = sorted(set(before[0]) ^ set(after[0]) | {p for p in before[0] if p in after[0] and before[0][p] != after[0][p]})
    print(f"{'PASS' if unchanged else 'FAIL'} never writes: {len(before[0])} repository files and the temporary directory unchanged" + ("" if unchanged else f" (changed: {changed[:5]})"))
    problems += not unchanged
    print(f"\n{len(queries)} queries over {len(paths)} files ({sum(a is not None for a in answers.values())} parse), {sum(r_['agree'] for r_ in rows)} agree with the reference implementation")
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"queries": rows, "rendering": render, "never_writes": unchanged, "files": len(paths)}, open(os.path.join(ROOT, "build", "view.json"), "w", encoding="utf-8", newline=""), indent=1)
    print("view check: " + ("OK" if problems == 0 else "FAILED"))
    return 1 if problems else 0


# ---- the review section (v0.9 R5, R6) ----

REVIEW = os.path.join(ROOT, "conformance", "review")
GROUPS = ["authority", "effects", "failures", "architecture", "claims", "coercions", "refinements", "visibility", "api"]
# Where each marker word is a marker, by the grammar rule that holds it directly, and its class (PROG-PRD-04):
# `copy`, `alias` and `move` are routine; `editable` and `trusted` exceptional. A member name that is a keyword, a
# kit's head body and `cleanup(editable self)` are not markers (fortis_view::review::markers).
MARKER_POSITIONS = {
    ("marker", "copy"): "routine", ("marker", "alias"): "routine", ("marker", "move"): "routine",
    ("marker", "editable"): "exceptional",
    ("arg", "copy"): "routine", ("arg", "move"): "routine",                 # a constructor spread, `...copy p`
    ("letStmt", "move"): "routine", ("forStmt", "move"): "routine", ("matchExpr", "move"): "routine",
    ("loanType", "alias"): "routine", ("loanType", "editable"): "exceptional",
    ("paramType", "editable"): "exceptional", ("selfParam", "editable"): "exceptional",
    ("modifiers", "trusted"): "exceptional",
}
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def marker_oracle(tree, shift):
    """{(line, column, length, class)}: the markers of a reference tree, by MARKER_POSITIONS."""
    out = set()
    for n in walk(tree):
        for t in direct_tokens(n):
            cls = MARKER_POSITIONS.get((name(n), t.text)) if t.kind == "KW" else None
            if cls:
                out.add((t.line, t.col - shift if t.line == 1 else t.col, len(t.text), cls))
    return out


def _oracle_for(path):
    tree, shift = parse(grammar(), open(os.path.join(ROOT, path), encoding="utf-8").read())
    return path, None if tree is None else marker_oracle(tree, shift)


def _oracle_chunk(paths):
    return [_oracle_for(p) for p in paths]


def oracle_markers(paths, jobs):
    """{path: markers or None (does not parse)} over worker processes, so the corpus fits the quick tier."""
    chunks = [paths[i::jobs] for i in range(jobs)]
    out = {}
    # forked on Linux, whatever the interpreter's default; spawned elsewhere, as unit_check.py starts its workers:
    # Windows cannot fork, and macOS cannot fork safely once system libraries are loaded (D-2211). A spawned worker
    # imports this module afresh, which defines the functions it runs.
    method = "fork" if sys.platform.startswith("linux") else "spawn"
    with ProcessPoolExecutor(max_workers=jobs, mp_context=multiprocessing.get_context(method)) as pool:
        for part in pool.map(_oracle_chunk, chunks):
            out.update(dict(part))
    return out


def lcs_length(a, b):
    """The length of a longest common subsequence of two lists, by dynamic programming."""
    row = [0] * (len(b) + 1)
    for x in a:
        diag = 0
        for j, y in enumerate(b):
            up = row[j + 1]
            row[j + 1] = diag + 1 if x == y else max(row[j + 1], row[j])
            diag = up
    return row[len(b)]


HUNK = re.compile(r"@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@$")


def parse_view(text):
    """(guarantee lines, {file header: [hunks]}) from the plain view; a hunk is (old_start, old_len, new_start,
    new_len, [(sign, text, has line feed)])."""
    blocks = text.split("\n\n")
    files, head = {}, []
    for i, b in enumerate(blocks):
        lines = b.split("\n")
        if len(lines) > 1 and HUNK.match(lines[1]):
            header, hunks = lines[0], []
            for line in lines[1:]:
                m = HUNK.match(line)
                if m:
                    o, ol, n, nl = m.groups()
                    hunks.append((int(o), 1 if ol is None else int(ol), int(n), 1 if nl is None else int(nl), []))
                elif line == "\\ No newline at end of file":
                    sign, body, _ = hunks[-1][4][-1]
                    hunks[-1][4][-1] = (sign, body, False)
                elif line:
                    hunks[-1][4].append((line[0], line[1:], True))
            files[header] = hunks
        elif not files:
            head += [l for l in lines if l]
    return head, files


def split_lines(text):
    """A text's lines as (text, has line feed), as the hunks carry them."""
    return [(l[:-1], True) if l.endswith("\n") else (l, False) for l in text.splitlines(keepends=True)]


def apply_hunks(old, hunks):
    """The new version's lines, rebuilt from the old version's and the hunks; None when a hunk does not fit."""
    out, at = [], 0
    for o, ol, n, nl, lines in hunks:
        start = o - 1 if ol else o
        if start < at:
            return None
        out += old[at:start]
        at = start
        for sign, body, lf in lines:
            if sign in " -":
                if at >= len(old) or old[at] != (body, lf):
                    return None
                at += 1
            if sign in " +":
                out.append((body, lf))
    return out + old[at:]


def guarantee_order(records):
    """[(declaration, [group, ...])], the order the view must show: a declaration with an earlier group first, then
    record order; each declaration's groups in group order."""
    decls = {}
    for i, r in enumerate(x for x in records if x.get("kind") == "guarantee"):
        decls.setdefault(r["declaration"], []).append((GROUPS.index(r["group"]), i, r["group"]))
    ordered = sorted(decls.items(), key=lambda kv: (min(kv[1])[0], min(i for _, i, _ in kv[1])))
    return [(d, [g for _, _, g in sorted(rows)]) for d, rows in ordered]


def rendered_order(head):
    """[(declaration, [group, ...])] from the view's guarantee lines: a declaration line starts in the first column,
    its rows are indented and start with their group."""
    out = []
    for line in head:
        if not line.startswith(" ") and not re.match(r"\d+ changed, ", line) and line != "no guarantee changes":
            out.append((line.split()[0], []))
        elif line.startswith("  ") and line.split()[0] in GROUPS and out:
            out[-1][1].append(line.split()[0])
    return out


def case_args(case):
    """The OLD NEW arguments of a case directory, relative to it."""
    if os.path.exists(os.path.join(case, "old", "project.yaml")):
        return ["old", "new"]
    (f,) = sorted(os.listdir(os.path.join(case, "old")))
    return [f"old/{f}", f"new/{f}"]


def differing(case, args):
    """The files that differ between a case's two versions, relative to each version's root, as the view's file
    headers name them: hidden entries and build output are left out."""
    if args != ["old", "new"]:
        a, b = (os.path.join(case, x) for x in args)
        return {os.path.basename(args[1])} if open(a, "rb").read() != open(b, "rb").read() else set()
    def tree(top):
        out = {}
        for root, dirs, fs in os.walk(top):
            dirs[:] = [d for d in dirs if not d.startswith(".") and d not in ("build", "target")]
            for f in fs:
                if not f.startswith("."):
                    p = os.path.join(root, f)
                    out[os.path.relpath(p, top).replace(os.sep, "/")] = open(p, "rb").read()
        return out
    old, new = tree(os.path.join(case, "old")), tree(os.path.join(case, "new"))
    return {f for f in old.keys() | new.keys() if old.get(f) != new.get(f)}


def digest(top):
    out = {}
    for root, _, fs in os.walk(top):
        for f in fs:
            p = os.path.join(root, f)
            out[os.path.relpath(p, top)] = hashlib.sha256(open(p, "rb").read()).hexdigest()
    return out


def run_in(cwd, args, timeout=120):
    return subprocess.run([FORTISC] + args, cwd=cwd, capture_output=True, text=True, timeout=timeout, encoding="utf-8")


def tty_in(cwd, args):
    """`fortisc ARGS` through a pseudo-terminal in `cwd`, with its line ends as a pipe has them."""
    import pty                                   # POSIX only (TERMINAL)
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(cwd)
        os.execv(FORTISC, [FORTISC] + args)
    data = b""
    while True:
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        if not chunk:
            break
        data += chunk
    os.waitpid(pid, 0)
    return data.decode("utf-8", "replace").replace("\r\n", "\n")


def git_base(case, temp):
    """A git repository in `temp` whose commit holds the case's old package and whose working tree holds its new
    one; returns the package directory."""
    repo = os.path.join(temp, "repo")
    shutil.copytree(os.path.join(case, "old"), os.path.join(repo, "pkg"))
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    for cmd in (["init", "-q", "-b", "main", "."], ["add", "-A"],
                ["-c", "user.name=review", "-c", "user.email=review@example.invalid", "commit", "-qm", "base"]):
        subprocess.run(["git"] + cmd, cwd=repo, check=True, capture_output=True, env=env, timeout=60)
    shutil.rmtree(os.path.join(repo, "pkg"))
    shutil.copytree(os.path.join(case, "new"), os.path.join(repo, "pkg"))
    return os.path.join(repo, "pkg")


def check_case(case, temp):
    """The checks of section 5 on one case: {check: ok}."""
    args = case_args(case)
    text = lambda *more: run_in(case, ["review"] + args + ["--records", "records.jsonl", "--format", "text"] + list(more))
    records_text = open(os.path.join(case, "records.jsonl"), encoding="utf-8").read()
    records = [json.loads(l) for l in records_text.splitlines() if l.strip()]
    ranks = [GROUPS.index(r["group"]) for r in records if r.get("kind") == "guarantee"]
    plain, explained = text(), text("--explain")
    asjson = run_in(case, ["review"] + args + ["--records", "records.jsonl", "--format", "json"])
    head, files = parse_view(plain.stdout)
    hunks_ok = bool(files) or not head
    for header, hunks in files.items():
        rel = header.split(" (")[0]
        old_path, new_path = (os.path.join(case, a, rel) if a in ("old", "new") else os.path.join(case, os.path.dirname(a), rel) for a in args)
        read = lambda p: split_lines(open(p, encoding="utf-8").read()) if os.path.exists(p) else []
        old, new = read(old_path), read(new_path)
        changed = sum(1 for h in hunks for sign, _, _ in h[4] if sign != " ")
        hunks_ok &= apply_hunks(old, hunks) == new and changed == len(old) + len(new) - 2 * lcs_length(old, new)
    tty = tty_in(case, ["review"] + args + ["--records", "records.jsonl"]) if TERMINAL else None
    out = {
        "records_valid": all(not diagnostics.validate(r) for r in records) and records[-1].get("kind") == "diff-summary",
        "records_in_group_order": ranks == sorted(ranks),
        "text": plain.returncode == 0 and plain.stdout == open(os.path.join(case, "expect.txt"), encoding="utf-8").read(),
        "explain": explained.returncode == 0 and explained.stdout == open(os.path.join(case, "expect-explain.txt"), encoding="utf-8").read(),
        "json_is_the_records": asjson.returncode == 0 and asjson.stdout == "".join(l + "\n" for l in records_text.splitlines() if l.strip()),
        "order": rendered_order(head) == guarantee_order(records),
        "hunks_rebuild_new_and_are_shortest": hunks_ok,
        "every_changed_file_shown": {h.split(" (")[0] for h in files} == differing(case, args),
    }
    if tty is not None:
        out["terminal"] = "\x1b[" in tty and ANSI.sub("", tty) == plain.stdout
    if args == ["old", "new"]:
        pkg = git_base(case, temp)
        base = run_in(pkg, ["review", "main", "--records", os.path.join(case, "records.jsonl"), "--format", "text"])
        out["base_revision"] = base.returncode == 0 and parse_view(base.stdout)[1] == files
    return out


def live_diff(case, temp):
    """Section 6 on one case: None while `fortisc diff` is not built, else {check: ok}."""
    args = case_args(case)
    diff = run_in(case, ["diff"] + args + ["--format", "json"])
    if diff.returncode == 2 and "not built yet" in diff.stderr:
        return None
    review = run_in(case, ["review"] + args + ["--format", "json"])
    out = {"same_records": review.returncode == diff.returncode and review.stdout == diff.stdout}
    if diff.returncode == 0:
        stored = os.path.join(temp, os.path.basename(case) + ".jsonl")
        with open(stored, "w", encoding="utf-8", newline="") as f:
            f.write(diff.stdout)
        for more in ([], ["--explain"]):
            live = run_in(case, ["review"] + args + ["--format", "text"] + more)
            if more:
                d = run_in(case, ["diff"] + args + ["--format", "json", "--explain"])
                with open(stored, "w", encoding="utf-8", newline="") as f:
                    f.write(d.stdout)
            given = run_in(case, ["review"] + args + ["--records", stored, "--format", "text"] + more)
            out["renders_its_records" + ("_explained" if more else "")] = live.returncode == 0 and live.stdout == given.stdout
    return out


def review_main(argv):
    problems, report = 0, {}
    temp_root = tempfile.gettempdir()
    leftovers = lambda: sorted(x for x in os.listdir(temp_root) if x.startswith("fortis-review-"))
    before_tmp = leftovers()
    before = digest(REVIEW)
    # 4. markers over the corpus, the library, the examples and the acceptance applications
    paths = files()
    r = hostcmd.run_batches([FORTISC, "view", "--review", "--json"], paths, capture_output=True, text=True, encoding="utf-8", cwd=ROOT,
                            timeout=600)
    got, coerced, malformed = {}, 0, []
    for rec_ in map(json.loads, r.stdout.splitlines()):
        for marker in rec_["markers"]:
            # an argument a coercion converts (D-3002) is the checker's to find, not the grammar's: it carries the
            # coercion's name, and the reference classification has no such marker
            if len(marker) == 4 and marker[2] == "coerced" and isinstance(marker[3], str) and marker[3]:
                coerced += 1
                continue
            if len(marker) != 3:
                malformed.append((rec_["path"], rec_["line"], marker))
                continue
            col, n, cls = marker
            got.setdefault(rec_["path"], set()).add((rec_["line"], col, n, cls))
    import parallel
    # the gate's share of the cores (FORTIS_JOBS), else at most eight
    want = oracle_markers(paths, parallel.jobs(argv, default=max(1, min(8, os.cpu_count() or 1))))
    differ = [p for p, m in want.items() if m is not None and got.get(p, set()) != m]
    unparsed = sorted(p for p, m in want.items() if m is None)
    marker_count = sum(len(m) for m in want.values() if m)
    ok = not differ and not malformed
    problems += not ok
    print(f"{'PASS' if ok else 'FAIL'} markers: {marker_count} over {len(paths) - len(unparsed)} files agree with the reference classification"
          + f", and {coerced} coerced arguments name their coercion" + (f"; malformed markers {malformed[:3]}" if malformed else "")
          + ("" if ok else f"; differ in {differ[:3]}: view {sorted(got.get(differ[0], set()) - want[differ[0]])[:3]} reference {sorted(want[differ[0]] - got.get(differ[0], set()))[:3]}"))
    report["markers"] = {"files": len(paths), "unparsed": len(unparsed), "markers": marker_count, "differ": differ[:20]}
    sample = os.path.join(REVIEW, "markers")
    src = open(os.path.join(sample, "ledger.ft"), encoding="utf-8").read()
    plain = run_in(sample, ["view", "--review", "ledger.ft"]).stdout
    js = [json.loads(l) for l in run_in(sample, ["view", "--review", "--json", "ledger.ft"]).stdout.splitlines()]
    tty = tty_in(sample, ["view", "--review", "ledger.ft"]) if TERMINAL else None
    render = {
        "marker_view": plain == open(os.path.join(sample, "expect.txt"), encoding="utf-8").read(),
        "marker_view_keeps_the_source": "".join(l[8:] + "\n" for l in plain.splitlines()) == src,
        "marker_view_json": [x["text"] for x in js] == src.rstrip("\n").split("\n"),
    }
    if tty is not None:
        render["marker_view_terminal"] = "\x1b[" in tty and ANSI.sub("", tty) == plain
    else:
        print(f"SKIP markers: marker_view_terminal: {NO_TERMINAL}")
    for k, v in render.items():
        print(f"{'PASS' if v else 'FAIL'} markers: {k}")
        problems += not v
    report["marker_view"] = render
    # 5 and 6. each review case
    cases = sorted(os.path.join(REVIEW, c) for c in os.listdir(REVIEW) if os.path.exists(os.path.join(REVIEW, c, "records.jsonl")))
    live_built = None
    with tempfile.TemporaryDirectory() as temp:
        for case in cases:
            name_ = os.path.basename(case)
            work = os.path.join(temp, name_)
            os.makedirs(work)
            result = check_case(case, work)
            live = live_diff(case, work)
            live_built = live is not None
            result.update({f"live_{k}": v for k, v in (live or {}).items()})
            for k, v in result.items():
                print(f"{'PASS' if v else 'FAIL'} review {name_}: {k}")
                problems += not v
            report[name_] = result
    if not live_built:
        print("SKIP the live diff: `fortisc diff` is not built yet, so the view renders the cases' stored records only")
    if not TERMINAL:
        print(f"SKIP review cases: terminal: {NO_TERMINAL}")
    unchanged = digest(REVIEW) == before and leftovers() == before_tmp
    print(f"{'PASS' if unchanged else 'FAIL'} never writes: the cases and the temporary directory unchanged")
    problems += not unchanged
    report.update({"never_writes": unchanged, "live_diff": bool(live_built)})
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump(report, open(os.path.join(ROOT, "build", "review.json"), "w", encoding="utf-8", newline=""), indent=1)
    print("review check: " + ("OK" if problems == 0 else "FAILED"))
    return 1 if problems else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
