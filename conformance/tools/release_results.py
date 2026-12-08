"""DEL-44 (DW-02): every fixture linked to a `LANG-` rule, judged on each release backend at this commit.

`python3 -I conformance/tools/release_results.py [-j N]` writes conformance/release/results.json, which
`plan_check.py --release` reads with the other result files (results keyed by fixture and backend).
`--rules LANG-xx-yy,...` or `--fixtures ID,...` judges only the fixtures linked to those rules, or those fixtures, and
writes build/release/subset-results.json (or `--out PATH`): a partial run is never the release's results file.

The release backends are the three implementations (PROG-TST-06/07):

- **interpreter**: the reference toolchain (`bin/fortis`): the reference checker judges `accept` and `reject`; the
  definitional interpreter runs `execute` fixtures (a program's row is execute_check.py's result, copied here only when
  it ran at this commit on the fixture as it is now; an `execute` package, which execute_check.py does not run, is run
  here with `bin/fortis run`).
- **vm**: the production frontend and the development VM (`fortisc`): `fortisc check` judges, an accepted module
  must build to validated typed IR (`fortisc mir`), and `fortisc vm` runs `execute` fixtures.
- **native**: the production frontend and the native backend: an accepted module must build to an executable
  (`fortisc build`), a rejected one must be refused before lowering, and `fortisc native` runs `execute` fixtures.

`expected` is `accept`, `reject:` and the declared codes, or the declared output; `observed` is what the backend did
(for `reject`, the declared codes it reported at their marked lines). Every command's exit status is kept, and a
crash is a failure whatever the command printed (X-1330): a command ended by a signal, by its deadline or with a
status a check never gives (a panic's 101, a usage error's 2), a check that exits 1 without an error record (a
traceback) or 0 with one, is observed as `crash: ...`, which no expectation equals and no defect accepts. A statement fragment of the documents is judged
in its context (conformance/doc-contexts) and a block importing an example package as a package
(conformance/doc-packages), as docs_check.py does. An execute program's expected output is its `// execute:` line,
also when its first line is `// execute-trace:`, and a program marked `// tests: run` runs its tests on the VM and
natively (`--tests`), as vm_check.py and native_check.py run it. The same holds for every other command the judgement reads
(X-1340): `fortisc syntax`, which says whether a fragment is a module and an accepted module is built to IR, must end
with status 0 and give its one line for the file, and a build that exits 0 with an error record is a crash too.

A result that is not PASS is KNOWN when an open release-blocking defect names it (`"results": {"fixtures": [ids],
"backends": [names]}`): the release stays blocked. It is ACCEPTED when an open defect that names it carries the
safety review's `accepted` decision and the result is a loud native refusal of a program the interpreter and the VM
run correctly (a build error, never other output), which a release carries as a known limitation (the owner's answer
to v1.0's Q5, X-1235). Any other result that is not PASS fails the run.
"""
import concurrent.futures
import hashlib
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
# the corpus reads captured values, so it runs under the permit-all telemetry plan (Language Reference 15; D-25)
os.environ.setdefault("FORTIS_TELEMETRY", "permit-all")
sys.path.insert(0, HERE)
import docs_check  # noqa: E402
import native_check  # noqa: E402
from release_record import CORE_MODULES  # noqa: E402
from vm_check import marked_tests  # noqa: E402
import hostcmd  # noqa: E402

FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))  # fortisc.exe on Windows (D-2218)
REFERENCE = [sys.executable, "-I", os.path.join(ROOT, "bin", "fortis")]
OUT = os.path.join(ROOT, "conformance", "release", "results.json")
SUBSET_OUT = os.path.join(ROOT, "build", "release", "subset-results.json")
WORK = os.path.join(ROOT, "build", "release")
SAFETY_REVIEW = "docs/delivery/safety-review.json"     # the maintainers' safety review (a planning file)
# a fixture importing a module outside the core (Programme 2.1's modules) is a kit-stage fixture: its group's release
KIT_IMPORT = re.compile(r"^\s*import\s+fortis\.(?!(?:" + "|".join(CORE_MODULES) + r")\b)\w", re.M)
# the first line's verdict; an `execute-trace` program is an execute program whose output is its `// execute:` line
VERDICT = re.compile(r"//\s*(accept|reject|execute(?:-trace)?|illustrative)\b\s*:?\s*(.*)")
EXECUTE = re.compile(r"^//[ \t]*execute:[ \t]*(.*)$", re.M)
# `fortisc build`'s refusal of a module or package that has no entry point (no executable to build)
NO_ENTRY = re.compile(r"not built: (?:no main|the manifest names no entry module)")
# a loud refusal by the native backend: a build error (an executable not built), never a different output
LOUD = re.compile(r"^(?:build-error:|unbuilt:)|^reject(?:-other)?:E-INT-\d{3}(?:,E-INT-\d{3})*$")
# the interpreter's execute results (execute_check.py), for the native defect rule
INTERP = {r["path"]: r for r in json.load(open(os.path.join(ROOT, "conformance", "execution", "results.json"), encoding="utf-8"))["results"]} \
    if os.path.exists(os.path.join(ROOT, "conformance", "execution", "results.json")) else {}


def sha(path):
    full = os.path.join(ROOT, path)
    if os.path.isdir(full):
        h = hashlib.sha256()
        # each file's `/` path below the directory, in the order of the `/` paths of its directories: the same digest
        # on every host (D-2200)
        for base, _, files in sorted(os.walk(full), key=lambda walked: walked[0][len(full):].replace(os.sep, "/")):
            for f in sorted(files):
                p = os.path.join(base, f)
                h.update(os.path.relpath(p, full).replace(os.sep, "/").encode())
                h.update(open(p, "rb").read())
        return h.hexdigest()
    with open(full, encoding="utf-8") as fh:
        return hashlib.sha256(fh.read().encode("utf-8")).hexdigest()


def program_entry(path, src):
    """A conformance program's (path, verdict, declared codes, marked (line, code) pairs, expected output)."""
    m = VERDICT.match(src)
    verdict = m.group(1) if m else "accept"
    if verdict == "execute-trace":
        verdict = "execute"
    codes = sorted(set(re.findall(r"E-[A-Z]+-\d+", m.group(2)))) if m and verdict == "reject" else []
    # a marked line may name several codes: those between `reject:` and the dash that starts the explanation
    marked = [(i, c) for i, l in enumerate(src.split("\n"), start=1) if not l.lstrip().startswith("//") and re.search(r"//\s*reject:", l)
              for c in re.findall(r"E-[A-Z]+-\d+", re.split(r"\s—\s|\s-\s", l.split("reject:", 1)[1], maxsplit=1)[0])]
    em = EXECUTE.search(src) if verdict == "execute" else None
    expected = em.group(1).strip() if em else None
    return (path, verdict, codes, marked, expected)


def read_json(path):
    with open(path, encoding="utf-8") as fh:
        return json.load(fh)


def rules_of(path, note=None):
    """The LANG rules a fixture is linked to: a corpus block's note, a program's `// covers:` lines or a package's
    expect.json `covers`."""
    if note is not None:
        return re.findall(r"LANG-\d\d-\d\d", note)
    full = os.path.join(ROOT, path)
    if os.path.isdir(full):
        ex = os.path.join(full, "expect.json")
        return [r for r in read_json(ex).get("covers", []) if r.startswith("LANG-")] if os.path.exists(ex) else []
    with open(full, encoding="utf-8") as fh:
        src = fh.read()
    return [r for line in re.findall(r"//\s*covers:([^\n]*)", src) for r in re.findall(r"LANG-\d\d-\d\d", line)]


def select(fixtures, rules=None, ids=None):
    """The fixtures linked to any of `rules`, or named in `ids`; every fixture when neither is given."""
    if not rules and not ids:
        return fixtures
    notes = {fx["id"]: fx.get("note", "") for fx in read_json(os.path.join(ROOT, "conformance", "corpus", "manifest.json"))["fixtures"]}
    return {fid: e for fid, e in fixtures.items()
            if (ids and fid in ids) or (rules and set(rules_of(e[0], notes.get(fid))) & set(rules))}


def linked():
    """Every fixture linked to a LANG rule: (id, path, verdict, declared codes, marked (line, code) pairs, expected output)."""
    out = {}
    for fx in read_json(os.path.join(ROOT, "conformance", "corpus", "manifest.json"))["fixtures"]:
        if fx["stage"] == "core" and re.search(r"LANG-\d\d-\d\d", fx.get("note", "")) and fx["verdict"] != "illustrative":
            out[fx["id"]] = (fx["path"], fx["verdict"], fx["codes"], [(m["line"], m["code"]) for m in fx["marked_lines"]], None)
    for name in sorted(os.listdir(os.path.join(ROOT, "conformance", "programs"))):
        if not name.endswith(".ft"):
            continue
        path = f"conformance/programs/{name}"            # a fixture's path is a `/` path on every host (D-2200)
        with open(os.path.join(ROOT, path), encoding="utf-8") as fh:
            src = fh.read()
        if not re.search(r"//\s*covers:.*LANG-\d\d-\d\d", src):
            continue
        if KIT_IMPORT.search(src):
            continue                                   # a kit-stage fixture: its group's release
        out["PRG-" + name[:-3]] = program_entry(path, src)
    pk = os.path.join(ROOT, "conformance", "packages")
    for name in sorted(os.listdir(pk)):
        ex = os.path.join(pk, name, "expect.json")
        if os.path.exists(ex):
            e = read_json(ex)
            if any(r.startswith("LANG-") for r in e.get("covers", [])):
                # a package declares one `code`, or several `codes`
                codes = sorted(set(e.get("codes") or ([e["code"]] if e.get("code") else [])))
                out["PKG-" + name] = (f"conformance/packages/{name}", e["verdict"], codes, [], e.get("expected"))
    return out


def run(args, cwd=ROOT, timeout=900):
    """(exit status, standard output, standard error); the status is None when the command passed its deadline."""
    try:
        r = subprocess.run(args, capture_output=True, text=True, cwd=cwd, timeout=timeout, encoding="utf-8")
    except subprocess.TimeoutExpired:
        return None, "", f"no result within its {timeout} s deadline"
    return r.returncode, r.stdout, r.stderr


def last_line(text):
    lines = [l for l in (text or "").strip().splitlines() if l.strip()]
    return lines[-1].strip()[:120] if lines else ""


# the statuses a command can end with (X-1330): a check accepts (0) or refuses (1); a program run, and a build, may
# also end with a program's own statuses of LR 10.8 (2, a dynamic check; 3, a defect). The toolchain's own 2 to 5
# (Delivery Programme 9.2) on a check, 4 and 5 elsewhere, and a Rust panic's 101 are crashes.
CHECK_STATUSES = (0, 1)
RUN_STATUSES = (0, 1, 2, 3)


def crash(code, stderr="", statuses=CHECK_STATUSES):
    """`crash: ...` when a command did not end as it can end (X-1330): a signal, its deadline, or a status outside
    `statuses`; None otherwise."""
    if code is None:
        return f"crash: {last_line(stderr) or 'no result within the deadline'}"
    if code < 0:
        return f"crash: signal {-code}" + (f": {last_line(stderr)}" if last_line(stderr) else "")
    if code not in statuses:
        return f"crash: exit {code}" + (f": {last_line(stderr)}" if last_line(stderr) else "")
    return None


def static_of(code, stdout, stderr, offset, verdict, codes, marked):
    """A check's judgement from its exit status and records: a check accepts with status 0 and no error record, and
    refuses with status 1 and at least one; anything else is a crash (X-1330)."""
    bad = crash(code, stderr)
    if bad:
        return bad
    found = codes_of(stdout, offset)
    if code == 1 and not found:
        return "crash: exit 1 without an error record" + (f": {last_line(stderr)}" if last_line(stderr) else "")
    if code == 0 and found:
        return "crash: exit 0 with error records " + ",".join(sorted({c for _, c in found}))
    return judge_static(found, verdict, codes, marked)


def run_observed(code, stdout, stderr):
    """The `observed:` line of `fortisc vm` or `fortisc native`, or the crash that ended the command (X-1330)."""
    return crash(code, stderr, RUN_STATUSES) or next((l[len("observed: "):] for l in stdout.splitlines() if l.startswith("observed: ")), "no run")


def interpreter_row(fid, path, digest, commit, expected, interp=None, resolve=None):
    """The interpreter's row of an execute program, from execute_check.py's result: copied only when that result ran
    at this commit on the fixture as it is now; otherwise a failing row saying what is missing (X-1330)."""
    interp = INTERP if interp is None else interp
    resolve = resolve or resolve_commit
    ex = interp.get(path)
    base = {"id": fid, "path": path, "verdict": "execute", "backend": "interpreter", "commit": commit, "sha256": digest,
            "command": "python3 -I conformance/tools/execute_check.py", "expected": expected, "stage": "core", "packages": []}
    if ex is None:
        return dict(base, status="FAIL", observed="no interpreter result (execute_check.py has none for this program)")
    if ex.get("sha256") != digest:
        return dict(base, status="FAIL", observed="no interpreter result for the fixture as it is now (execute_check.py ran an older text)")
    if not ex.get("commit") or resolve(ex["commit"]) != resolve(commit):
        return dict(base, status="FAIL", observed=f"no interpreter result at this commit (execute_check.py ran at {ex.get('commit') or 'no commit'})")
    observed = ex.get("observed")
    if observed is None:
        return dict(base, status="FAIL", observed="no observation in execute_check.py's result")
    return dict(base, status="PASS" if ex.get("status") == "PASS" and observed == expected else "FAIL", observed=observed)


def resolve_commit(commit, cache={}):
    """The full commit a name resolves to in this repository, or None (an empty, ambiguous or unknown name)."""
    if not commit:
        return None
    if commit not in cache:
        r = subprocess.run(["git", "rev-parse", "--verify", "--quiet", f"{commit}^{{commit}}"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8")
        cache[commit] = r.stdout.strip() if r.returncode == 0 and r.stdout.strip() else None
    return cache[commit]


# the forms `fortisc syntax` reads a file as
SYNTAX_FORMS = ("module", "statements")
SYNTAX_CODE = re.compile(r"E-[A-Z]+-\d{3}")
SYNTAX_AT = re.compile(r"\d+:\d+")


def syntax_form(path, runner=None):
    """(form, None) for the form `fortisc syntax` reads `path` as, or (None, `crash: ...`) when the command did not
    give an answer it can give (X-1340): it must end with status 0 and print exactly one line for the file, `PATH ok
    FORM` or `PATH CODE LINE:COL FORM` (tab-separated), FORM one of SYNTAX_FORMS. A signal, its deadline, another
    status, an invalid record or any other output is a crash, which no expectation equals."""
    code, so, se = (runner or run)([FORTISC, "syntax", path])
    bad = crash(code, se, (0,))
    if bad:
        return None, bad
    lines = so.splitlines()
    f = lines[0].split("\t") if len(lines) == 1 else []
    ok = (len(f) == 3 and f[0] == path and f[1] == "ok" and f[2] in SYNTAX_FORMS) or \
         (len(f) == 4 and f[0] == path and SYNTAX_CODE.fullmatch(f[1]) and SYNTAX_AT.fullmatch(f[2]) and f[3] in SYNTAX_FORMS)
    if not ok:
        return None, "crash: fortisc syntax gave no answer for the file: " + (repr(so[:80]) if so.strip() else (last_line(se) or "no output"))
    return f[-1], None


def target_of(fid, path, verdict):
    """The file or package a backend judges: the fixture itself, its fragment in context, or its package; (None,
    `crash: ...`) when `fortisc syntax` could not say which form a fragment is (X-1340)."""
    src = open(os.path.join(ROOT, path), encoding="utf-8").read() if os.path.isfile(os.path.join(ROOT, path)) else ""
    if not path.startswith("conformance/corpus/"):
        return os.path.join(ROOT, path), 0
    feats = docs_check.features(src)
    if "package" in feats:
        return docs_check.as_package(fid, src), 0
    form, bad = syntax_form(path)
    if bad:
        return None, bad
    if form != "module":
        placed = docs_check.in_context(fid, src)
        if placed is None:
            return None, 0
        text, offset = placed
        target = os.path.join(WORK, "contexts", fid + ".ft")
        os.makedirs(os.path.dirname(target), exist_ok=True)
        open(target, "w", encoding="utf-8", newline="").write(text)
        return target, offset
    return os.path.join(ROOT, path), 0


def codes_of(stdout, offset):
    found = set()
    for l in stdout.splitlines():
        if l.startswith("{"):
            try:
                r = json.loads(l)
            except json.JSONDecodeError:
                continue
            if r.get("severity", "error") == "error" and "code" in r:
                found.add((r["line"] - offset, r["code"]))
    return found


# codes of the build-time plan step (PROG-VM-04), which `check` never reports: judged where a program is run or built
BUILD_TIME = {"E-EFF-030"}


def judge_static(found, verdict, codes, marked):
    if verdict in ("accept", "execute"):
        return "accept" if not found else "reject:" + ",".join(sorted({c for _, c in found}))
    # each marked code at its line; a declared code no line marks may be reported anywhere
    marked_codes = {c for _, c in marked}
    hit = sorted({c for (ln, c) in marked if (ln, c) in found} | {c for c in codes if c not in marked_codes and any(c == fc for _, fc in found)})
    return "reject:" + ",".join(hit) if hit else ("accept" if not found else "reject-other:" + ",".join(sorted({c for _, c in found})))


def one(fid, entry, commit):
    path, verdict, codes, marked, expected_out = entry
    target, offset = target_of(fid, path, verdict)
    rows = []
    expected = "accept" if verdict == "accept" else ("reject:" + ",".join(sorted(codes)) if verdict == "reject" else (expected_out or ""))
    digest = sha(path)

    def row(backend, observed, command):
        rows.append({"id": fid, "path": path, "verdict": verdict, "backend": backend, "status": "PASS" if observed == expected else "FAIL", "commit": commit,
                     "sha256": digest, "command": command, "expected": expected, "observed": observed, "stage": "core", "packages": []})

    if target is None:
        # a crash reading the fragment's form fails every backend: none of them judged the fixture (X-1340)
        for be in ("interpreter", "vm", "native"):
            row(be, offset if isinstance(offset, str) else "no context for the fragment", f"fortisc syntax {path}" if isinstance(offset, str) else "")
        return rows
    rel = os.path.relpath(target, ROOT).replace(os.sep, "/")
    # a program marked `// tests: run` runs its tests on the VM and natively, as the harnesses run it (D-326)
    tests = ["--tests"] if verdict == "execute" and os.path.isfile(target) and marked_tests(target) else []
    build_time = verdict == "reject" and codes and set(codes) <= BUILD_TIME
    if build_time:
        # the plan step: refused by `run` on the interpreter, `vm` on the VM and `build` natively
        # a program command writes its check records to standard error (D-906), and the VM its `observed:` line to
        # standard output: the refusal is the records of the code the VM says it refused with, at their own lines
        # (D-2176)
        code, so, se = run(REFERENCE + ["run", "--format", "json", rel])
        row("interpreter", crash(code, se, RUN_STATUSES) or judge_static(codes_of(so + "\n" + se, offset), verdict, codes, marked), f"bin/fortis run --format json {rel}")
        code, so, se = run([FORTISC, "vm", rel])
        said = {l.split("refused:", 1)[1] for l in so.splitlines() if l.startswith("observed: refused:")}
        refused = {(ln, c) for (ln, c) in codes_of(so + "\n" + se, offset) if c in said}
        row("vm", crash(code, se, RUN_STATUSES) or judge_static(refused, verdict, codes, marked), f"fortisc vm {rel}")
        code, so, se = run([FORTISC, "build", "--format", "json", "--out", os.path.join(WORK, "bin", fid), rel], timeout=1800)
        row("native", crash(code, se, RUN_STATUSES) or judge_static(codes_of(so + "\n" + se, offset), verdict, codes, marked), f"fortisc build --format json {rel}")
        return rows
    # interpreter: the reference checker; an execute program's run is execute_check.py's result, and an execute
    # package (which execute_check.py does not run) is run here with `bin/fortis run`
    if verdict != "execute":
        code, so, se = run(REFERENCE + ["check", "--format", "json", rel])
        row("interpreter", static_of(code, so, se, offset, verdict, codes, marked), f"bin/fortis check --format json {rel}")
    elif os.path.isdir(target):
        code, so, se = run(REFERENCE + ["run", rel])
        bad = crash(code, se, RUN_STATUSES)
        row("interpreter", bad or ("|".join(so.splitlines()) if code == 0 else f"exit {code}: " + "|".join(so.splitlines())), f"bin/fortis run {rel}")
    else:
        # an execute program's interpreter result is execute_check.py's, at this commit (X-1330)
        rows.append(interpreter_row(fid, path, digest, commit, expected))
    # vm: the production check, validated IR, and the VM for an execute fixture
    code, so, se = run([FORTISC, "check", "--format", "json", rel])
    static = static_of(code, so, se, offset, verdict, codes, marked)
    if verdict == "reject" or static != "accept":
        row("vm", static, f"fortisc check --format json {rel}")
    elif verdict == "execute":
        code, so, se = run([FORTISC, "vm"] + tests + [rel])
        row("vm", run_observed(code, so, se), " ".join(["fortisc vm"] + tests + [rel]))
    else:
        # an accepted module must also build to validated IR: its form is `fortisc syntax`'s answer, whose crash or
        # malformed answer is a failing row, never a fragment passed without `mir` (X-1340)
        form, bad = syntax_form(rel) if rel.endswith(".ft") else (None, None)
        if bad:
            row("vm", bad, f"fortisc syntax {rel}")
        elif os.path.isdir(target) or form == "module":
            code, _, se = run([FORTISC, "mir", rel])
            row("vm", crash(code, se, RUN_STATUSES) or ("accept" if code == 0 else "unbuilt: " + se.strip()[:120]), f"fortisc mir {rel}")
        else:
            row("vm", "accept", f"fortisc check --format json {rel}")
    # native: refused before lowering, built to an executable, or run
    if verdict == "execute":
        code, so, se = run([FORTISC, "native"] + tests + [rel], timeout=1800)
        obs = run_observed(code, so, se)
        # a defect aborts the process natively and ends only the task on the other backends (10.8): the native
        # expectation is the interpreter's lines up to the defect, then the defect (native_check.py's rule)
        interp = INTERP.get(path)
        if obs != expected and interp is not None and native_check.native_defect_consequence(interp, {"observed": obs}, os.path.join(ROOT, path)):
            rows.append({"id": fid, "path": path, "verdict": verdict, "backend": "native", "status": "PASS", "commit": commit, "sha256": digest,
                         "command": " ".join(["fortisc native"] + tests + [rel]), "expected": obs, "observed": obs, "stage": "core", "packages": [],
                         "note": f"the interpreter's {expected!r} up to the defect, then the process aborts (Language Reference 10.8)"})
        else:
            row("native", obs, " ".join(["fortisc native"] + tests + [rel]))
    else:
        exe = os.path.join(WORK, "bin", fid)
        os.makedirs(os.path.dirname(exe), exist_ok=True)
        code, so, se = run([FORTISC, "build", "--format", "json", "--out", exe, rel], timeout=1800)
        # a module's check records come on standard output, a package manifest's refusal on standard error (D-1878):
        # either is the build's refusal
        found = codes_of(so + "\n" + se, offset)
        if crash(code, se, RUN_STATUSES):
            row("native", crash(code, se, RUN_STATUSES), f"fortisc build --format json {rel}")
        elif code == 0 and found:
            # a build that succeeds while it reports an error is no answer a build gives, as for a check (X-1340)
            row("native", "crash: exit 0 with error records " + ",".join(sorted({c for _, c in found})), f"fortisc build --format json {rel}")
        elif not found and NO_ENTRY.search(so + se):
            # a module or package with no entry point is no executable: natively it is lowered, checked by rustc and
            # run as its test harness (`fortisc native --tests`), which also judges its tests' declarations
            # (native_check.py's rule for accepted programs)
            code, so, se = run([FORTISC, "native", "--tests", rel], timeout=1800)
            row("native", crash(code, se, RUN_STATUSES) or judge_harness(so + "\n" + se, offset, verdict, codes, marked), f"fortisc native --tests {rel}")
        elif verdict == "reject" and code == 0 and not found and holds_tests(target):
            # a program's build leaves its test syntax out (D-893), so a fault only the tests hold is judged where
            # native code builds them, the test harness, as `fortisc check` judges it on the VM (D-2176)
            code, so, se = run([FORTISC, "native", "--tests", rel], timeout=1800)
            row("native", crash(code, se, RUN_STATUSES) or judge_harness(so + "\n" + se, offset, verdict, codes, marked), f"fortisc native --tests {rel}")
        elif verdict == "reject":
            row("native", judge_static(found, verdict, codes, marked), f"fortisc build --format json {rel}")
        else:
            row("native", "accept" if code == 0 else (judge_static(found, verdict, codes, marked) if found else "unbuilt: " + (se or so).strip()[-120:]), f"fortisc build {rel}")
    return rows


# a test, property or examples block at the start of a line, as parity_check.py finds one
TEST_SYNTAX = re.compile(r"^\s*(?:test|property|examples)\b", re.M)


def holds_tests(target):
    """Whether a module, or any module of a package, declares a test, property or examples block."""
    files = [target] if os.path.isfile(target) else [os.path.join(d, f) for d, _, fs in os.walk(target) for f in fs if f.endswith(".ft")]
    for f in files:
        with open(f, encoding="utf-8") as h:
            if TEST_SYNTAX.search(h.read()):
                return True
    return False


def judge_harness(stdout, offset, verdict, codes, marked):
    """The native judgement of a module without an entry point, from `fortisc native --tests` (its standard output and
    error, where the refusal's records are): the refusal's codes, or `accept` when rustc checked the generated crate
    and its tests ran. Whether the tests pass is the tests' own judgement (an accept fixture may declare failing ones)."""
    found = codes_of(stdout, offset)
    obs = next((l[len("observed: "):] for l in stdout.splitlines() if l.startswith("observed: ")), "no run")
    if verdict == "reject" or found:
        return judge_static(found, verdict, codes, marked)
    built = "rustc=generated_checked" in stdout
    if built and re.fullmatch(r"\d+ passed, \d+ failed", obs):
        return "accept"
    return "unbuilt: " + obs[:120] if not built else "tests: " + obs[:120]


def interpreter_passes(fid, path, rows, interp):
    """Whether the interpreter judged the fixture correctly: its row here, or execute_check.py's result for an
    execute program (whose digest must still match the fixture)."""
    own = next((r for r in rows if r["id"] == fid and r["backend"] == "interpreter"), None)
    if own is not None:
        return own["status"] == "PASS"
    ex = interp.get(path)
    return bool(ex) and ex.get("status") == "PASS" and ex.get("sha256") == sha(path)


def classify(rows, defects, reviews, interp=None):
    """Mark each result that is not PASS as KNOWN or ACCEPTED, from the open defects that name it (module docstring).
    Returns the results that fail the run."""
    interp = INTERP if interp is None else interp
    open_defects = [d for d in defects if d.get("status") == "open" and d.get("results")]
    by_fixture = {}
    for r in rows:
        by_fixture.setdefault(r["id"], []).append(r)
    for r in rows:
        if r["status"] == "PASS":
            continue
        for d in open_defects:
            rs = d["results"]
            if r["id"] not in rs.get("fixtures", []) or r["backend"] not in rs.get("backends", []):
                continue
            if d.get("release_blocking"):
                r["status"], r["defect"] = "KNOWN", d["id"]
                break
            peers = by_fixture[r["id"]]
            if (reviews.get(d["id"], {}).get("decision") == "accepted" and r["backend"] == "native" and LOUD.search(r["observed"] or "")
                    and any(p["backend"] == "vm" and p["status"] == "PASS" for p in peers)
                    and interpreter_passes(r["id"], r["path"], peers, interp)):
                r["status"], r["defect"] = "ACCEPTED", d["id"]
                break
    return [r for r in rows if r["status"] not in ("PASS", "KNOWN", "ACCEPTED")]


def main(argv):
    def opt(name):
        return argv[argv.index(name) + 1] if name in argv else None
    jobs = int(opt("-j") or max(2, (os.cpu_count() or 4) // 2))
    rules = [x for x in (opt("--rules") or "").split(",") if x]
    ids = [x for x in (opt("--fixtures") or "").split(",") if x]
    out = opt("--out") or (SUBSET_OUT if rules or ids else OUT)
    commit = subprocess.run(["git", "rev-parse", "--short", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip()
    fixtures = select(linked(), rules, ids)
    if (rules or ids) and not fixtures:
        print(f"release results: no linked fixture matches {rules or ids}")
        return 1
    # the runtime crates are built once before the parallel builds share them
    run([FORTISC, "build", "--format", "json", "--out", os.path.join(WORK, "bin", "warm"), "conformance/programs/eff_noalloc_ok.ft"], timeout=1800)
    rows = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        for r in pool.map(lambda kv: one(kv[0], kv[1], commit), sorted(fixtures.items())):
            rows.extend(r)
    rows.sort(key=lambda r: (r["id"], r["backend"]))
    # The register and the safety review are maintainers' planning files: without them no failure is KNOWN or
    # ACCEPTED, so every failure fails the run.
    import planning
    defects_path = planning.optional(planning.DEFECTS, "release-results", "listing failures against the open defects (every failure fails)")
    defects = json.load(open(defects_path, encoding="utf-8"))["defects"] if defects_path else []
    review_path = planning.optional(SAFETY_REVIEW, "release-results", "accepting loud native refusals (every failure fails)")
    reviews = {x["defect"]: x for x in json.load(open(review_path, encoding="utf-8")).get("reviews", [])} if review_path else {}
    fails = classify(rows, defects, reviews)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    doc = {"commit": commit, "results": rows}
    if rules or ids:
        doc["subset"] = {"rules": rules, "fixtures": ids}
    json.dump(doc, open(out, "w", encoding="utf-8", newline=""), indent=1)
    titles = {d["id"]: d.get("summary") or d.get("title") or "" for d in defects}
    for r in rows:
        if r["status"] in ("KNOWN", "ACCEPTED"):
            why = "release-blocking defect" if r["status"] == "KNOWN" else "loud native refusal carried by"
            print(f"{r['status']} {r['id']} on {r['backend']}: {r['observed'][:100]!r} ({why} {r['defect']}: {titles.get(r['defect'], '')[:120]})")
    for r in fails:
        print(f"FAIL {r['id']} on {r['backend']}: expected {r['expected']!r}, observed {r['observed'][:160]!r}")
    by = {}
    for r in rows:
        c = by.setdefault(r["backend"], {"PASS": 0, "KNOWN": 0, "ACCEPTED": 0, "FAIL": 0})
        c[r["status"] if r["status"] in c else "FAIL"] += 1
    print(f"\n{len(fixtures)} linked fixtures; " + "; ".join(f"{b}: {c['PASS']} pass, {c['KNOWN']} known defect, {c['ACCEPTED']} accepted refusal, {c['FAIL']} fail"
                                                     for b, c in sorted(by.items())))
    print(f"release results ({os.path.relpath(out, ROOT).replace(os.sep, '/')}): " + ("OK" if not fails else "FAILED"))
    return 1 if fails else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
