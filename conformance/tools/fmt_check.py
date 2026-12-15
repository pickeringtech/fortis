"""DEL-41 criterion 1 and DEL-43 criterion 3: `fortis fmt` is idempotent, preserves the parse tree on every
fixture, and prints back every inferred fact (Programme 9.3, PROG-AGT-06, X-130).

`python3 -I conformance/tools/fmt_check.py [--json] [--jobs N]`

The files are judged at once in worker processes (the reference parser runs in-process), and the goldens of each
later criterion at once in threads (conformance/tools/parallel.py; `--jobs N`, or the gate's FORTIS_JOBS); every row
and line is in the files' order. A native run holds its program's crate while it builds and runs (chains.py).

For every `.ft` file of the corpus, the package fixtures, the library, the examples, the acceptance application and
the benchmarks, `fortisc fmt` formats it once and then formats the result again. The following must hold:

1. the second formatting changes nothing: `fmt(fmt(x)) == fmt(x)`;
2. the formatted text has the same parse tree as the original under the **reference** parser
   (conformance/tools/parser.py, independent of the formatter's own check), comparing rule names and token kinds and
   texts, without positions or the text of newline tokens; a statement fragment is parsed as a block, as the
   conformance harness parses one. The permitted differences are a reprinted fact: a `pure` or `noalloc` added to
   a modifier list, in canonical order (the formatter itself checks that the module then checks as before), and an
   old form v0.0.2 rewrites (X-345): a `Void` return type after `)`, an `editable` before a receiver or a callee
   (a place followed by `(`), and the `move` of `return move` or `return (move` (the formatter checks that the
   module then checks with the same records, and the program's tokens must be the original's with only those
   removed), and a `pure` written beside `coercion`, which implies it (LR 8.5, X-1413);
3. layout does not matter: the file with every line re-indented at random (lines inside a multi-line token
   untouched), trailing spaces and extra blank lines added, formats to the same text as the file itself;
4. the formatter never reports a defect;
6. **the v0.0.2 reading migrations** (X-345): every `.ft` of `conformance/fmt/migrate` formats, migrations included,
   to its `.formatted` file, idempotently, and an accepted module stays accepted and does what it did: its tests give
   the same results, or its `main` the same output and exit status, before and after, on the interpreter and on the
   VM (D-324, D-329). The migrations rewrite the entry
   `main`, a test's `or fail` and a map lookup's copy (fortis-fmt `migrate`), and their result is not the same tree, so
   criteria 1 to 3 and 5 run with `--no-migrate`, which leaves those three alone (the old-form deletions of criterion
   2 still apply): the corpus keeps its v0.0.1 forms until the migration stream rewrites them;
5. **inferred-fact coverage** (Programme 9.3): every fact 9.3 requires in formatted source is either printed back by
   the formatter or required by the checker. Printed back: a contract's single-word modifiers after its name (X-130);
   a lambda's inferred `pure` and `noalloc` are not (LR 8.2, X-345), which `lambdas.ft` pins; the golden corpus
   `conformance/fmt/facts` must format to its `.formatted` files, idempotently, and an accepted module must stay
   accepted (a rejected one is laid out only, apart from its `Void` return types, which are syntax: X-345).
   Required: a closure kind weaker than the body needs (`E-FUN-010`), a call-site marker left out (`E-OWN-001`)
   and a loan result without its `from` region (`E-OWN-053`) are rejected, so no accepted module lacks them.

6. **rewrites into the reading forms** (X-345): `fortis fmt` rewrites an accepted module into the v0.0.2 forms where
   they mean the same (a pun, an or-pattern arm, a checked operator, a bare variant; fortis-types `migrate`) and says
   so on standard error. Such a file's parse tree changes by design: its layout alone (`fmt --layout`) must keep the
   tree, the rewritten module must check (the formatter refuses otherwise), and the golden corpus
   `conformance/fmt/rewrites` must format to its `.formatted` files, idempotently, accepted.

7. **conversion retirements** (X-552, X-553): `conformance/fmt/conversions` pins each resolved rewrite and names that
   must stay. Both versions check with both checkers and every execute fixture runs on the interpreter, VM and
   native backend against its expected output, with equal failure records. Proved validation retains its Outcome
   wrapper where its consumer needs an outcome; a directly enclosing failure handler is dropped when proved
   unreachable (X-542).
   `--no-migrate` leaves these rewrites disabled for the existing corpus's snapshots.

8. **Shipped programs are canonical** (D-730): examples (the ledger among them) and guide programs must already
   satisfy `fmt(x) == x` under `fortisc fmt --layout --check`. Release streams leave accepted old
   forms for the dedicated migration pass; criteria 6 and 7 still exercise migrations and execution. Guide package modules are
   checked together with their manifest; illustrative fragments and deliberately invalid syntax are excluded.

9. **Claims** (R30, X-856): every `.ft` of `conformance/fmt/claims` is changed by `fmt --claims --write` into its
   `.formatted` file (`--check` exits 1 before and 0 after), both versions check with both checkers, and the
   program runs on the interpreter, the VM and natively with the same output and records before and after.

A file the formatter refuses because it does not parse is listed with its header; each must be a fixture whose
verdict expects a syntax error, an illustrative fragment, or a Language Reference statement example: `fortis fmt`
reads a file as `check` reads it, as a module, and refuses what that reading refuses (X-1226, X-1297), while the
syntax runner reads a statement example as a function body (LR 0).
"""
import contextlib
import difflib
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import chains  # noqa: E402
import lexer   # noqa: E402
import parallel  # noqa: E402
import parser  # noqa: E402
from tree import children, is_node, name  # noqa: E402

FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
DIRS = ["conformance/corpus", "conformance/programs", "conformance/packages", "library", "reference/library", "examples", "acceptance", "benchmarks"]


def files():
    out = []
    for d in DIRS:
        for root, dirs, fs in os.walk(os.path.join(ROOT, d)):
            dirs[:] = sorted(x for x in dirs if not x.startswith(".") and x not in ("build", "target"))
            # `/` on every host: a row names its file so, and the path seeds the file's scramble (D-2200)
            out += [os.path.relpath(os.path.join(root, f), ROOT).replace(os.sep, "/") for f in sorted(fs) if f.endswith(".ft")]
    return out


REPRINTABLE = ("pure", "noalloc")
ORDER = ["trusted", "pure", "noalloc", "async", "try", "recovers"]


def shape(node, mods) -> str:
    """The tree without positions; each modifier list's words go to `mods` instead, in order."""
    if not is_node(node):
        if node.kind in ("NL", "NEWLINE"):
            return node.kind
        if node.kind == "BLOCK":
            block = lexer.scan_block(node.text)
            return f"BLOCK={block.tag!r}:{block.segments!r}:{[h[0] for h in block.holes]!r}"
        return f"{node.kind}={node.text}"
    if name(node) == "modifiers":
        words = [t.text for t in children(node) if not is_node(t)]
        mods.append(words)
        return "(modifiers " + " ".join(w for w in words if w not in ORDER) + ")"
    return "(" + name(node) + " " + " ".join(shape(c, mods) for c in children(node)) + ")"


def tree_of(rec, src):
    mods = []
    try:
        return shape(rec.parse(lexer.lex(src), "module"), mods), mods
    except Exception:  # noqa: BLE001
        mods = []
        return shape(rec.parse(lexer.lex("{ " + src + "\n}\n"), "block"), mods), mods


def same_program(a, b):
    """(equal, facts): the trees equal except for reprinted facts; `facts` counts the words added."""
    (sa, ma), (sb, mb) = a, b
    if sa != sb or len(ma) != len(mb):
        return False, 0
    added = 0
    for x, y in zip(ma, mb):
        # the contracts are kept in their order; the single words are a set, which the formatter writes in canonical
        # order and once each (LR 8.1, D-59.4), adding only reprintable facts
        if [w for w in x if w not in ORDER] != [w for w in y if w not in ORDER]:
            return False, 0
        words = [w for w in y if w in ORDER]
        extra = [w for w in words if w not in x]
        if len(set(words)) != len(words) or not {w for w in x if w in ORDER} <= set(words) or any(w not in REPRINTABLE for w in extra):
            return False, 0
        ranks = [ORDER.index(w) for w in words]
        if ranks != sorted(ranks):
            return False, 0
        added += len(extra)
    return True, added


def returned_in_parens(toks, i):
    """Whether the token at `i` follows `return` and one or more `(` only: the `move` of `return (move x)`."""
    j = i - 1
    while j >= 0 and toks[j].text == "(":
        j -= 1
    return j < i - 1 and j >= 0 and toks[j].text == "return"


def old_forms_removed(src, once):
    """The old forms `fortis fmt` dropped (X-345), when the only differences between the two texts' tokens are those
    and reprinted facts; None when anything else differs. A dropped token must be a `Void` right after `)`, a `move`
    right after `return` (or `return (`), or an `editable` before a place that a `(` follows (a receiver or a
    callee), a list's element included (`editable us[0].fill(6)`; D-2549), or a `pure` among the modifiers before
    `coercion`, which implies it (LR 8.5)."""
    def toks(text):
        try:
            return [t for t in lexer.lex(text) if t.kind not in ("NL", "NEWLINE", "EOF")]
        except Exception:  # noqa: BLE001
            return None
    a, b = toks(src), toks(once)
    if a is None or b is None:
        return None
    sm = difflib.SequenceMatcher(a=[(t.kind, t.text) for t in a], b=[(t.kind, t.text) for t in b], autojunk=False)
    removed = []
    for op, i1, i2, j1, j2 in sm.get_opcodes():
        if op == "equal":
            continue
        if op == "insert" and all(t.text in REPRINTABLE for t in b[j1:j2]):
            continue
        if op != "delete":
            return None
        for i in range(i1, i2):
            t, prev = a[i], (a[i - 1] if i > 0 else None)
            if t.text == "Void" and prev is not None and prev.text == ")":
                pass
            elif t.text == "move" and prev is not None and (prev.text == "return" or returned_in_parens(a, i)):
                pass                # `return move x`, and `return (move x)`, which is `return (x)` (D-313)
            elif t.text == "pure" and any(x.text == "coercion" for x in a[i + 1:i + 6]) and \
                    all(x.text in ("noalloc", "async", "try", "recovers", "coercion") for x in a[i + 1:next(k for k in range(i + 1, len(a)) if a[k].text == "coercion") + 1]):
                pass                # `pure` beside `coercion`, which implies it (LR 8.5, X-1413)
            elif t.text == "editable":
                j = i + 1
                if j >= len(a) or not (a[j].kind == "LOWER" or a[j].text == "self"):
                    return None
                j += 1
                while j + 1 < len(a):
                    if a[j].text == "." and a[j + 1].kind in ("LOWER", "KW"):
                        j += 2
                    elif a[j].text == "[" and j + 2 < len(a) and a[j + 1].kind in ("INT", "LOWER") and a[j + 2].text == "]":
                        j += 3              # a list's element, at a literal index or a binding's (D-2549)
                    else:
                        break
                if j >= len(a) or a[j].text != "(":
                    return None
            else:
                return None
            removed.append(t.text)
    return removed


def scramble(src: str, rnd: random.Random) -> str:
    """Random indentation, trailing spaces and doubled blank lines; a line inside a multi-line token is kept."""
    inner, opens = set(), set()
    for t in lexer.lex(src):
        n = t.text.count("\n")
        if n and t.kind not in ("NL", "NEWLINE"):
            inner.update(range(t.line + 1, t.line + n + 1))
            opens.add(t.line)             # trailing spaces on this line would belong to the token
    out = []
    for i, line in enumerate(src.split("\n"), start=1):
        if i in inner:
            out.append(line)
            continue
        body = line.strip()
        if not body:
            out.append(" " * rnd.randint(0, 3))
            if rnd.random() < 0.3:
                out.append("")
            continue
        out.append(" " * rnd.randint(0, 9) + body + ("" if i in opens else " " * rnd.randint(0, 2)))
    return "\n".join(out)


def fmt(text, migrate=False):
    with tempfile.NamedTemporaryFile("w", suffix=".ft", delete=False, encoding="utf-8", newline="") as f:
        f.write(text)
        path = f.name
    try:
        r = subprocess.run([FORTISC, "fmt"] + ([] if migrate else ["--no-migrate"]) + [path], capture_output=True, text=True, timeout=120, encoding="utf-8")
        return r.returncode, r.stdout, r.stderr
    finally:
        os.unlink(path)


MIGRATE = os.path.join(ROOT, "conformance", "fmt", "migrate")
FORTIS = os.path.join(ROOT, "bin", "fortis")


def behaviour(path):
    """What a module does, to compare a migration's two versions: its tests' results (each test and case with its
    status, actual and expected), or its `main`'s output and exit status, on the interpreter and on the VM; None
    for a module with neither. Evidence lines are left out: a migration may remove lines above a test."""
    src = open(path, encoding="utf-8").read()
    if re.search(r"^(test|property) ", src, re.M):
        def results(lines):
            out = []
            for line in lines:
                if line.strip().startswith("{"):
                    r = json.loads(line)
                    if r.get("kind") == "test-result":
                        ev = r.get("evidence") if isinstance(r.get("evidence"), dict) else {}
                        out.append((r["test"], r["case"], r["status"], str(ev.get("actual", "")), str(ev.get("expected", ""))))
            return out
        i = subprocess.run([sys.executable, "-I", FORTIS, "test", "--format", "json", path], capture_output=True, text=True, cwd=ROOT, timeout=300, encoding="utf-8")
        v = subprocess.run([FORTISC, "test", "--format", "json", path], capture_output=True, text=True, cwd=ROOT, timeout=300, encoding="utf-8")
        return {"interpreter": (i.returncode, results(i.stderr.splitlines())), "vm": (v.returncode, results(v.stderr.splitlines()))}
    if re.search(r"^(export\s+)?((try|recovers)\s+)*func\s+main\s*\(", src, re.M):
        i = subprocess.run([sys.executable, "-I", FORTIS, "run", path], capture_output=True, text=True, cwd=ROOT, timeout=300, encoding="utf-8")
        v = subprocess.run([FORTISC, "vm", path], capture_output=True, text=True, cwd=ROOT, timeout=300, encoding="utf-8")
        observed = "\n".join(l for l in v.stdout.splitlines() if l.startswith("observed: "))
        # a reading of the system clock differs from run to run, so it is compared as a reading
        clock = lambda s: re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "<now>", s)  # noqa: E731
        return {"interpreter": (i.returncode, clock(i.stdout)), "vm": (v.returncode, clock(observed))}
    return None


def migrations(jobs=1):
    """Rows for criterion 6: each migration golden formats to its `.formatted` text, idempotently, checks as before
    and does what it did (`behaviour`); `jobs` goldens at once (threads: each waits on its child processes)."""
    return parallel.run_all(migration_row, sorted(x for x in os.listdir(MIGRATE) if x.endswith(".ft")), jobs)


def migration_row(f):
    """One migration golden's row (`migrations`)."""
    path = os.path.join(MIGRATE, f)
    src = open(path, encoding="utf-8").read()
    want = open(path[:-3] + ".formatted", encoding="utf-8").read()
    code, once, err = fmt(src, migrate=True)
    code2, twice, _ = fmt(once, migrate=True)
    before = subprocess.run([FORTISC, "check", path], capture_output=True, text=True, encoding="utf-8").stdout.strip() == ""
    # the migrated text beside a copy of the original, under the original's name, so that the two runs differ
    # only in the text
    d = tempfile.mkdtemp(prefix="fortis-migrate-")
    try:
        moved = os.path.join(d, f)
        with open(moved, "w", encoding="utf-8", newline="") as t:
            t.write(once)
        after = subprocess.run([FORTISC, "check", moved], capture_output=True, text=True, encoding="utf-8").stdout.strip() == ""
        same = True
        if before and after:
            was, now = behaviour(path), behaviour(moved)
            same = was == now
    finally:
        shutil.rmtree(d, ignore_errors=True)
    ok = code == 0 and once == want and twice == once and (after if before else True) and same
    detail = err[:200] if code else ("" if once == want else "differs from the .formatted file")
    if not same:
        detail = f"runs differently after the migration: before {was}, after {now}"[:400]
    return {"migration": f, "ok": ok, "accepted": before, "ran": was is not None if before and after else False, "detail": detail}


CONVERSIONS = os.path.join(ROOT, "conformance", "fmt", "conversions")


def conversion_behaviour(path):
    """Actual output and failure records on each backend, independent of source positions and build evidence."""
    runs = {}
    for backend, cmd in (
        ("interpreter", [sys.executable, "-I", FORTIS, "run", path]),
        ("vm", [FORTISC, "vm", path]),
        ("native", [FORTISC, "native", path]),
    ):
        # goldens run at once: a native run holds the step's native builds (chains.native_lock)
        with chains.native_lock() if backend == "native" else contextlib.nullcontext():
            r = subprocess.run(cmd, capture_output=True, text=True, cwd=ROOT, timeout=300, encoding="utf-8")
        observed = "|".join(r.stdout.splitlines()) if backend == "interpreter" else "\n".join(l[len("observed: "):] for l in r.stdout.splitlines() if l.startswith("observed: "))
        records = []
        for line in (r.stdout + "\n" + r.stderr).splitlines():
            line = line.removeprefix("record: ")
            if line.startswith("{"):
                try:
                    record = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if record.get("kind") in ("runtime-failure", "runtime-defect"):
                    records.append({key: record.get(key) for key in ("kind", "code", "message", "payload", "reported_by")})
        runs[backend] = {"exit": r.returncode, "observed": observed, "records": records}
    # A conversion golden may also exercise a test body, where implicit handling and table-row facts differ
    # from ordinary functions. Run those before and after on the same three backends too (D-505).
    if re.search(r"^(test|property) ", open(path, encoding="utf-8").read(), re.M):
        import tests_check
        for backend, run in (("interpreter", tests_check.fortis_test), ("vm", tests_check.test), ("native", tests_check.native_tests)):
            result = run(path)
            recs = result[-1]
            runs[backend]["tests"] = {
                "exit": result[0],
                "results": [(r["test"], r["case"], r["status"]) for r in recs if r.get("kind") == "test-result"],
                "failures": [{key: r.get(key) for key in ("kind", "code", "message", "payload", "reported_by")}
                             for r in recs if r.get("kind") in ("runtime-failure", "runtime-defect")],
            }
    return runs


def conversions(jobs=1):
    """Retirements are resolved by identity and preserve execution on all three backends (LR 6.13, X-552); `jobs`
    goldens at once (threads; a native build holds its crate, `conversion_behaviour`)."""
    return parallel.run_all(conversion_row, sorted(x for x in os.listdir(CONVERSIONS) if x.endswith(".ft")), jobs)


def conversion_row(f):
    """One conversion golden's row (`conversions`)."""
    path = os.path.join(CONVERSIONS, f)
    src = open(path, encoding="utf-8").read()
    want = open(path[:-3] + ".formatted", encoding="utf-8").read()
    code, once, err = fmt(src, migrate=True)
    code2, twice, _ = fmt(once, migrate=True)
    note_file = path[:-3] + ".notes"
    expected_notes = open(note_file, encoding="utf-8").read().splitlines() if os.path.exists(note_file) else []
    with tempfile.TemporaryDirectory(prefix="fortis-conversions-") as directory:
        moved = os.path.join(directory, f)
        with open(moved, "w", encoding="utf-8", newline="") as out:
            out.write(once)
        checks = [subprocess.run(cmd + [p], capture_output=True, text=True, timeout=120, encoding="utf-8").returncode == 0
                  for p in (path, moved)
                  for cmd in ([sys.executable, "-I", FORTIS, "check"], [FORTISC, "check"])]
        expected = re.search(r"^// execute: (.*)$", src, re.M)
        was = conversion_behaviour(path) if all(checks) and expected else None
        now = conversion_behaviour(moved) if all(checks) and expected else None
        same = was == now
        runs_ok = not expected or (was is not None and all(v["exit"] == 0 and v["observed"] == expected.group(1)
            and ("tests" not in v or (v["tests"]["exit"] == 0 and all(r[2] == "pass" for r in v["tests"]["results"])))
            for v in was.values()))
        # The command requested by users is --write: start with the original, then check the written fixed point.
        with open(moved, "w", encoding="utf-8", newline="") as out:
            out.write(src)
        write = subprocess.run([FORTISC, "fmt", "--write", moved], capture_output=True, text=True, timeout=120, encoding="utf-8")
        wrote = write.returncode == 0 and open(moved, encoding="utf-8").read() == once
        write_again = subprocess.run([FORTISC, "fmt", "--write", moved], capture_output=True, text=True, timeout=120, encoding="utf-8")
        wrote = wrote and write_again.returncode == 0 and open(moved, encoding="utf-8").read() == once
    ok = code == code2 == 0 and once == want and twice == once and all(checks) and same and runs_ok and wrote and all(note in err for note in expected_notes)
    detail = "" if ok else (f"golden={once == want}, idempotent={twice == once}, checks={checks}, write={wrote}, "
                             f"before={was}, after={now}, stderr={err[:250]}")
    return {"conversion": f, "ok": ok, "ran": was is not None, "detail": detail}


CLAIMS = os.path.join(ROOT, "conformance", "fmt", "claims")


def claims(jobs=1):
    """Criterion 9 (R30, X-856): `fmt --claims` writes its golden, is idempotent, keeps both checkers' verdicts and
    runs as before on the interpreter, the VM and natively; `jobs` goldens at once, as `conversions`."""
    return parallel.run_all(claims_row, sorted(x for x in os.listdir(CLAIMS) if x.endswith(".ft")), jobs)


def claims_row(f):
    """One claims golden's row (`claims`)."""
    path = os.path.join(CLAIMS, f)
    src = open(path, encoding="utf-8").read()
    want = open(path[:-3] + ".formatted", encoding="utf-8").read()
    with tempfile.TemporaryDirectory(prefix="fortis-claims-") as directory:
        moved = os.path.join(directory, f)
        with open(moved, "w", encoding="utf-8", newline="") as out:
            out.write(src)
        pending = subprocess.run([FORTISC, "fmt", "--claims", "--check", moved], capture_output=True, text=True, timeout=120, encoding="utf-8")
        write = subprocess.run([FORTISC, "fmt", "--claims", "--write", moved], capture_output=True, text=True, timeout=120, encoding="utf-8")
        once = open(moved, encoding="utf-8").read()
        again = subprocess.run([FORTISC, "fmt", "--claims", "--check", moved], capture_output=True, text=True, timeout=120, encoding="utf-8")
        checks = [subprocess.run(cmd + [p], capture_output=True, text=True, timeout=120, encoding="utf-8").returncode == 0
                  for p in (path, moved)
                  for cmd in ([sys.executable, "-I", FORTIS, "check"], [FORTISC, "check"])]
        expected = re.search(r"^// execute: (.*)$", src, re.M)
        was = conversion_behaviour(path) if all(checks) and expected else None
        now = conversion_behaviour(moved) if all(checks) and expected else None
    # a golden without `// execute:` is judged by both checkers only
    runs_ok = not expected or (was is not None and was == now and all(v["exit"] == 0 and v["observed"] == expected.group(1) for v in was.values()))
    ok = (pending.returncode == 1 and write.returncode == 0 and once == want and once != src and again.returncode == 0
          and not again.stdout and all(checks) and runs_ok)
    detail = "" if ok else (f"check={pending.returncode}, write={write.returncode} {write.stderr[:200]}, golden={once == want}, "
                             f"again={again.returncode} {again.stdout[:200]}, checks={checks}, before={was}, after={now}")
    return {"claims": f, "ok": ok, "ran": was is not None, "detail": detail}


FACTS = os.path.join(ROOT, "conformance", "fmt", "facts")
REWRITES = os.path.join(ROOT, "conformance", "fmt", "rewrites")
# the 9.3 facts the checker requires: a fixture leaving each out, and its code
REQUIRED = [
    ("closure kind", "conformance/programs/fun_kind_too_weak.ft", "E-FUN-010"),
    ("parameter-mode marker at a call site", "conformance/programs/own_adv_from_without_marker.ft", "E-OWN-001"),
    ("`from` region", "conformance/programs/own_from_no_origin.ft", "E-OWN-053"),
]


def facts_coverage(jobs=1):
    """Rows for criterion 5; `jobs` goldens at once (threads)."""
    rows = parallel.run_all(fact_row, [(d, x) for d in (FACTS, REWRITES) for x in sorted(os.listdir(d)) if x.endswith(".ft")], jobs)
    for what, fixture, code_want in REQUIRED:
        out = subprocess.run([FORTISC, "check", "--format", "text", os.path.join(ROOT, fixture)], capture_output=True, text=True, encoding="utf-8").stdout
        rows.append({"fact": f"required: {what}", "ok": f" {code_want} " in out, "fixture": fixture, "code": code_want})
    return rows


def fact_row(golden):
    """One golden's row of criterion 5 (`facts_coverage`): (its directory, its file name)."""
    d, f = golden
    path = os.path.join(d, f)
    src = open(path, encoding="utf-8").read()
    want = open(path[:-3] + ".formatted", encoding="utf-8").read()
    code, once, err = fmt(src)
    code2, twice, _ = fmt(once)
    checked = subprocess.run([FORTISC, "check", path], capture_output=True, text=True, encoding="utf-8").stdout
    with tempfile.NamedTemporaryFile("w", suffix=".ft", delete=False, encoding="utf-8", newline="") as t:
        t.write(once)
    after = subprocess.run([FORTISC, "check", t.name], capture_output=True, text=True, encoding="utf-8").stdout
    os.unlink(t.name)
    accepted = checked.strip() == ""
    layout_only = once == fmt_layout(src) or set(old_forms_removed(src, once) or ["?"]) == {"Void"}   # X-345: Void is syntax
    ok = code == 0 and once == want and twice == once and (after.strip() == "" if accepted else layout_only)
    return {"fact": f"{'rewritten' if d == REWRITES else 'reprinted'} ({f})", "ok": ok, "accepted": accepted, "detail": err[:200] if code else ""}


def fmt_layout(text):
    with tempfile.NamedTemporaryFile("w", suffix=".ft", delete=False, encoding="utf-8", newline="") as f:
        f.write(text)
        path = f.name
    try:
        return subprocess.run([FORTISC, "fmt", "--layout", path], capture_output=True, text=True, timeout=120, encoding="utf-8").stdout
    finally:
        os.unlink(path)


def canonical(path, label):
    """Check canonical layout; release-wide rewriting and fact reprinting are a separate pass."""
    result = subprocess.run([FORTISC, "fmt", "--layout", "--check", path], capture_output=True, text=True,
                            cwd=ROOT, timeout=600, encoding="utf-8")
    detail = (result.stdout + result.stderr).strip().replace(path, label)
    return {"path": label, "ok": result.returncode == 0, "exit": result.returncode, "detail": detail}


def shipped_sources(jobs=1):
    """All shipped examples (examples/apps/ledger, the pilot's application, among them) and complete guide programs,
    including rejected typed programs; `jobs` checks at once (threads)."""
    import docset_check
    rows = parallel.run_all(lambda path: canonical(os.path.join(ROOT, path), path), ("examples",), jobs)
    fixtures, problems = docset_check.collect([p for p in docset_check.doc_pages() if p.startswith("docs/guide/")])
    rows.extend({"path": p["id"], "ok": False, "detail": p["detail"]} for p in problems)
    with tempfile.TemporaryDirectory(prefix="fortis-fmt-guide-") as directory:
        targets = []
        for fixture in fixtures:
            blocks = fixture.get("blocks", [fixture])
            if fixture["verdict"] == "illustrative" or any(
                    code.startswith("E-SYN-") for block in blocks for code in block["codes"]):
                continue
            page = os.path.join(directory, docset_check.slug(fixture["page"]))
            if "package" in fixture:
                target = os.path.join(page, fixture["package"])
                sources = dict(fixture["files"])
                sources[fixture["package"] + "/project.yaml"] = fixture["manifest"]
            else:
                name = fixture["id"].rsplit("#", 1)[1] + ".ft"
                target = os.path.join(page, name)
                sources = {name: fixture["src"]}
            for name, source in sources.items():
                dest = os.path.join(page, name)
                os.makedirs(os.path.dirname(dest), exist_ok=True)
                with open(dest, "w", encoding="utf-8", newline="") as out:
                    out.write(source)
            targets.append((target, fixture["id"]))
        # Write every package first, so page-local dependencies keep their ordinary relative paths.
        rows.extend(parallel.run_all(lambda target: canonical(*target), targets, jobs))
    return rows


def statements(rec, src):
    """Whether the syntax runner reads a source as a statement example (run.py `judge`'s form `statements`): a file
    `fortis fmt` refuses, as `check` does, because it is no module (X-1226, X-1297)."""
    import run
    saved = run.RECORDS[:]
    try:
        return run.judge(rec, src)[5] == "statements"
    finally:
        run.RECORDS[:] = saved


_REC = []      # the grammar, loaded once per process (before the workers fork, so they share it)


def grammar():
    if not _REC:
        _REC.append(parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf")))
    return _REC[0]


def main(argv):
    grammar()
    jobs = parallel.jobs(argv)
    # every file on its own, in worker processes (the reference parser runs in-process); rows in the files' order
    judged = parallel.run_all(format_row, files(), jobs, processes=True)
    rows = [row for row, _ in judged]
    problems = sum(n for _, n in judged)
    formatted = [r for r in rows if r["status"] == "formatted"]
    refused = [r for r in rows if r["status"] == "not formatted"]
    for r in rows:
        if r["status"] == "defect" or (r["status"] == "formatted" and not (r["idempotent"] and r["tree_equal"] and r["layout_free"])) or (r["status"] == "not formatted" and not r["expected"]):
            print(f"FAIL {r['path']}: {r}")
    print(f"{len(rows)} files: {len(formatted)} formatted, {sum(r['idempotent'] for r in formatted)} idempotent, "
          f"{sum(r['tree_equal'] for r in formatted)} with the reference parse tree unchanged, {sum(r['layout_free'] for r in formatted)} format the same after random re-indentation, "
          f"{sum(r['changed'] for r in formatted)} changed by formatting, {sum(r.get('facts', 0) for r in formatted)} inferred facts printed back in {sum(1 for r in formatted if r.get('facts'))} files, "
          f"{sum(r.get('old_forms', 0) for r in formatted)} old forms rewritten in {sum(1 for r in formatted if r.get('old_forms'))} files (X-345), "
          f"{sum(1 for r in formatted if r.get('rewritten'))} rewritten into the reading forms; "
          f"{len(refused)} not formatted (syntax-error fixtures and fragments: {sum(r['expected'] for r in refused)} expected); "
          f"{sum(r['status'] == 'defect' for r in rows)} formatter defects")
    coverage = facts_coverage(jobs)
    for c in coverage:
        print(f"{'PASS' if c['ok'] else 'FAIL'} inferred-fact coverage: {c['fact']}" + (f" ({c['code']} in {c['fixture']})" if "code" in c else ""))
        problems += not c["ok"]
    migrated = migrations(jobs)
    for m in migrated:
        print(f"{'PASS' if m['ok'] else 'FAIL'} migration {m['migration']}" + (f": {m['detail']}" if m["detail"] else ""))
        problems += not m["ok"]
    converted = conversions(jobs)
    for row in converted:
        print(f"{'PASS' if row['ok'] else 'FAIL'} conversion {row['conversion']}" + (f": {row['detail']}" if row["detail"] else ""))
        problems += not row["ok"]
    shipped = shipped_sources(jobs)
    for row in shipped:
        print(f"{'PASS' if row['ok'] else 'FAIL'} canonical source {row['path']}" + (f": {row['detail']}" if row["detail"] else ""))
        problems += not row["ok"]
    claimed = claims(jobs)
    for row in claimed:
        print(f"{'PASS' if row['ok'] else 'FAIL'} claims {row['claims']}" + (f": {row['detail']}" if row["detail"] else ""))
        problems += not row["ok"]
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        json.dump({"rows": rows, "facts": coverage, "migrations": migrated, "conversions": converted, "shipped": shipped, "claims": claimed},
                  open(os.path.join(ROOT, "build", "fmt.json"), "w", encoding="utf-8", newline=""), indent=1)
    print("fmt check: " + ("OK" if problems == 0 else "FAILED"))
    return 1 if problems else 0


def format_row(p):
    """Criteria 1 to 4 for one file: (its row, the problems it counts)."""
    rec = grammar()
    problems = 0
    src = open(os.path.join(ROOT, p), encoding="utf-8").read()
    code, once, err = fmt(src)
    row = {"path": p}
    if code == 4 or "defect" in err:
        row.update(status="defect", detail=err.strip()[:300])
        problems += 1
    elif code != 0:
        head = src.splitlines()[0] if src.strip() else ""
        syntax = re.search(r"E-SYN-\d+", head) is not None or head.startswith(("// illustrative", "// base:")) or statements(rec, src)
        row.update(status="not formatted", detail=head[:120], expected=syntax)
        problems += not syntax
    else:
        code2, twice, err2 = fmt(once)
        idem = code2 == 0 and twice == once
        code3, again, err3 = fmt(scramble(src, random.Random(p)))
        row["layout_free"] = code3 == 0 and again == once
        rewritten = "into the reading forms" in err
        try:
            if rewritten:
                # rewritten into the reading forms (X-345): the layout alone keeps the tree, and the formatter has
                # checked the rewritten module
                same, _ = same_program(tree_of(rec, src), tree_of(rec, fmt_layout(src)))
                facts = 0
            else:
                same, facts = same_program(tree_of(rec, src), tree_of(rec, once))
            if not same and not rewritten:
                # X-345: the old forms the rewrite dropped are the only other difference permitted
                removed = old_forms_removed(src, once)
                if removed:
                    same, row["old_forms"] = True, len(removed)
                    facts = sum(1 for t in lexer.lex(once) if t.text in REPRINTABLE) - sum(1 for t in lexer.lex(src) if t.text in REPRINTABLE)
        except Exception as e:  # noqa: BLE001
            same, facts = False, 0
            row["detail"] = f"reference parser: {e}"
        row.update(status="formatted", idempotent=idem, tree_equal=same, changed=once != src, facts=facts, rewritten=rewritten)
        problems += not (idem and same and row["layout_free"])
    return row, problems


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
