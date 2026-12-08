"""Runs the resolver over every package fixture in conformance/packages that has an expect.json and
writes conformance/packages/results.json (results keyed by fixture id and backend `names`). A reject fixture's
optional `at` list positions its records: `package/src/module.ft:LINE`, relative to conformance/packages.

The fixtures are judged at once in worker processes (`--jobs N`, or the gate's FORTIS_JOBS; conformance/tools/
parallel.py), and their rows and lines come back in the fixtures' order; a module file run natively holds its crate,
build/native-prod/fx_<stem>, which another fixture's module of the same name shares: the native commands hold the
step's native builds (chains.native_lock), one at a time, each within its own deadline."""
import hashlib
import json
import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import chains  # noqa: E402
import diagnostics  # noqa: E402
import parallel  # noqa: E402
import parser   # noqa: E402
import project    # noqa: E402
import resolve  # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
sys.path.insert(0, ROOT)
from checker import check  # noqa: E402
PK = os.path.join(ROOT, "conformance", "packages")


def pinned(records):
    """Records as a fixture's expect.json `records` pins them, in a canonical order: file name, line, column, code,
    message and candidates. A fixture that pins its records must produce exactly those (frontend_check.py holds the
    production frontend to the same list)."""
    out = [{"file": os.path.basename(r.get("file", "")), "line": r.get("line"), "column": r.get("column"), "code": r.get("code"),
            "message": r.get("message"), "candidates": r["candidates"] if "candidates" in r else (r.get("fields") or {}).get("candidates")}
           for r in records]
    return sorted(out, key=lambda x: json.dumps(x, sort_keys=True))


def _observed(out):
    return next((l[len("observed: "):] for l in out.splitlines() if l.startswith("observed: ")), "")


def package_audits(text):
    """Read the same audit records from interpreter stderr, VM records and native records."""
    from vm_check import audits
    rows = []
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("record: "):
            line = line[len("record: "):]
        if line.startswith("{"):
            try:
                rows.append(json.loads(line))
            except json.JSONDecodeError:
                continue
        elif line.startswith("kind="):
            rows.append(dict(part.split("=", 1) for part in line.split("; ") if "=" in part))
    return audits(rows)


def judge_runfile(name, d, expect):
    """A module file under `src/` is the package (D-327): a package error refuses and writes no binary, and a valid
    module runs the package program. Returns a list of problems."""
    files = expect["runfile"]
    if isinstance(files, str):
        files = [files]
    fortis = [sys.executable, "-I", os.path.join(ROOT, "bin", "fortis")]
    fortisc = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
    problems = []
    out_root = os.path.join(ROOT, "build", "runfile")
    os.makedirs(out_root, exist_ok=True)

    def run(args, timeout):
        return subprocess.run(args, capture_output=True, text=True, cwd=ROOT, timeout=timeout, encoding="utf-8")

    def native(path):
        # build/native-prod/fx_<file stem>: another fixture's module file may have the same name (chains.native_lock)
        with chains.native_lock():
            return run([fortisc, "native", path], 600)

    if expect["verdict"] == "reject":
        code = expect.get("code") or (expect.get("codes") or [""])[0]
        denied = expect.get("must_not_print")
        for rel in files:
            target = os.path.join(d, rel)
            got = run(fortis + ["run", target], 120)
            blob = got.stdout + got.stderr
            if got.returncode == 0 or code not in blob or (denied and denied in got.stdout.splitlines()):
                problems.append(f"fortis run {rel}: exit {got.returncode} out {got.stdout!r} err {got.stderr[-200]!r}")
            vm = run([fortisc, "vm", target], 180)
            obs = _observed(vm.stdout)
            if vm.returncode == 0 or not obs.startswith("refused:" + code) or (denied and denied in obs.split("|")):
                problems.append(f"fortisc vm {rel}: exit {vm.returncode} observed {obs!r}")
            outbin = os.path.join(out_root, name + "-" + rel.replace("/", "_"))
            if os.path.lexists(outbin):
                os.remove(outbin)
            bld = run([fortisc, "build", "--out", outbin, target], 600)
            if bld.returncode == 0 or os.path.exists(outbin):
                problems.append(f"fortisc build {rel}: exit {bld.returncode} binary {os.path.exists(outbin)}")
            nat = native(target)
            nobs = _observed(nat.stdout)
            if not nobs.startswith("refused:" + code) or (denied and denied in nobs.split("|")):
                problems.append(f"fortisc native {rel}: exit {nat.returncode} observed {nobs!r}")
        return problems

    def interp(path):
        return run(fortis + ["run", path], 120)

    def vm(path):
        return run([fortisc, "vm", path], 180)

    def built(path, tag):
        outbin = os.path.join(out_root, tag)
        if os.path.lexists(outbin):
            os.remove(outbin)
        bld = run([fortisc, "build", "--out", outbin, path], 600)
        if bld.returncode != 0 or not os.path.exists(outbin):
            return bld.returncode, None, (bld.stdout + bld.stderr)[-400:]
        ran = run([outbin], 60)
        return ran.returncode, ran.stdout, ran.stderr

    def origins(text):
        found_rows = []
        for line in text.splitlines():
            line = line.strip()
            if line.startswith("record: "):
                line = line[len("record: "):].strip()
            if not line.startswith("{"):
                continue
            try:
                rec = json.loads(line)
            except json.JSONDecodeError:
                continue
            if rec.get("kind") == "runtime-failure":
                found_rows.append(rec.get("origin"))
        return found_rows

    suffix = expect.get("origin_suffix")
    found = {}
    audit_found = {}

    def note(label, text, audit_text=None):
        if suffix:
            found[label] = origins(text)
        if "audit_at" in expect:
            audit_found[label] = package_audits(text if audit_text is None else audit_text)

    base_i, base_v, base_n = interp(d), vm(d), native(d)
    base_b = built(d, name + "-dir")
    note("interpreter dir", base_i.stderr)
    note("vm dir", base_v.stderr, base_v.stdout + base_v.stderr)
    note("native dir", base_n.stdout)
    note("build dir", base_b[2] or "")
    want = expect.get("expected")
    got_lines = "|".join(base_i.stdout.splitlines())
    if base_i.returncode != 0 or (want is not None and got_lines != want):
        problems.append(f"package interpreter: exit {base_i.returncode} {got_lines!r} want {want!r} {base_i.stderr[-200]!r}")
    if base_v.returncode != 0 or (want is not None and _observed(base_v.stdout) != want):
        problems.append(f"package vm: exit {base_v.returncode} {_observed(base_v.stdout)!r}")
    if base_n.returncode != 0 or (want is not None and _observed(base_n.stdout) != want):
        problems.append(f"package native: exit {base_n.returncode} {_observed(base_n.stdout)!r}")
    if base_b[1] is None or base_b[0] != 0 or (want is not None and "|".join(base_b[1].splitlines()) != want):
        problems.append(f"package build: exit {base_b[0]} out {base_b[1]!r} {base_b[2]!r}")
    for rel in files:
        target = os.path.join(d, rel)
        one_i = interp(target)
        if (one_i.returncode, one_i.stdout) != (base_i.returncode, base_i.stdout):
            problems.append(f"fortis run {rel}: exit {one_i.returncode} {one_i.stdout!r} {one_i.stderr[-200]!r}")
        one_v = vm(target)
        if one_v.returncode != base_v.returncode or _observed(one_v.stdout) != _observed(base_v.stdout):
            problems.append(f"fortisc vm {rel}: exit {one_v.returncode} {_observed(one_v.stdout)!r}")
        one_n = native(target)
        if one_n.returncode != base_n.returncode or _observed(one_n.stdout) != _observed(base_n.stdout):
            problems.append(f"fortisc native {rel}: exit {one_n.returncode} {_observed(one_n.stdout)!r}")
        one_b = built(target, name + "-" + rel.replace("/", "_"))
        if one_b[0] != base_b[0] or one_b[1] != base_b[1]:
            problems.append(f"fortisc build {rel}: exit {one_b[0]} out {one_b[1]!r} {one_b[2]!r}")
        if suffix or "audit_at" in expect:
            note(f"interpreter {rel}", one_i.stderr)
            note(f"vm {rel}", one_v.stderr, one_v.stdout + one_v.stderr)
            note(f"native {rel}", one_n.stdout)
            note(f"build {rel}", one_b[2] or "")
    if "audit_at" in expect:
        baseline = audit_found.get("interpreter dir", [])
        for label, rows in audit_found.items():
            if rows != baseline or [row[1] for row in rows] != expect["audit_at"]:
                problems.append(f"audit records {label}: {rows!r}, expected sites {expect['audit_at']!r}")
    if suffix:
        groups = list(found.values())
        flat = [o for group in groups for o in group]
        same = bool(groups) and all(group == groups[0] and group for group in groups)
        files_ok = all(isinstance(o, dict) and str(o.get("file", "")).endswith(suffix) for o in flat)
        if not (same and files_ok and flat):
            shown = {k: v[:2] for k, v in found.items()}
            problems.append(f"origin file: suffix {suffix!r} {shown}")
    return problems


def dir_hash(d):
    """The fixture directory's digest, the same on every host (results.json commits it): each file's path relative to
    `d`, written with `/`, then its bytes, in the order of the `/` relative directories (D-2200)."""
    h = hashlib.sha256()
    for base, _, files in sorted(os.walk(d), key=lambda w: w[0][len(d):].replace(os.sep, "/")):
        for f in sorted(files):
            p = os.path.join(base, f)
            h.update(os.path.relpath(p, d).replace(os.sep, "/").encode()); h.update(open(p, "rb").read())
    return h.hexdigest()


def at_places(at):
    """The (file, line) of each `at` entry, `package/path.ft:LINE` relative to conformance/packages, with the file as
    a record names it: `/` on every host (D-2200)."""
    return {("conformance/packages/" + a.rsplit(":", 1)[0], int(a.rsplit(":", 1)[1])) for a in at}


def committed_message(message):
    """A record's message as results.json commits it: a path under the checkout written relative to it, with `/` on
    every host (D-2200)."""
    prefix = ROOT + os.sep
    portable = re.sub(re.escape(prefix) + r"[^\s:`'\"]+", lambda m: prefix + m.group(0)[len(prefix):].replace(os.sep, "/"), message)
    return portable.replace(prefix, "")


_REC = []      # the grammar, loaded once per process (before the workers fork, so they share it)


def grammar():
    if not _REC:
        _REC.append(parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf")))
    return _REC[0]


def main(argv):
    grammar()
    commit = subprocess.run(["git", "rev-parse", "--short", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8").stdout.strip()
    names = [name for name in sorted(os.listdir(PK)) if os.path.exists(os.path.join(PK, name, "expect.json"))]
    # each fixture is judged on its own, in worker processes (the reference checker runs in-process); the results, and
    # the lines each judgement prints, come back in the fixtures' order
    judged = parallel.run_all(judge_fixture, [(name, commit) for name in names], parallel.jobs(argv), processes=True)
    results, failures = [], 0
    for result, lines, ok in judged:
        for line in lines:
            print(line)
        failures += not ok
        results.append(result)
    json.dump({"results": results}, open(os.path.join(PK, "results.json"), "w", encoding="utf-8", newline=""), indent=2)
    print(f"\n{len(results)} package fixtures, {failures} FAIL")
    return 1 if failures else 0


def judge_fixture(item):
    """One package fixture's judgement: (its results.json row, the lines it prints, whether it passed)."""
    name, commit = item
    rec = grammar()
    out = []
    print = out.append  # noqa: A001  (the judgement's lines, printed by main in the fixtures' order)
    d = os.path.join(PK, name)
    ex = os.path.join(d, "expect.json")
    expect = json.load(open(ex, encoding="utf-8"))
    ps = None
    name_only = False
    try:
        ps = resolve.PackageSet(d, PK, rec)
        records = ps.run()
        name_only = any(r.get("severity", "error") == "error" for r in records)
    except project.ManifestError as e:
        records = [resolve.manifest_record(e, os.path.join(d, "project.yaml"))]
    if ps is not None and not any(r.get("severity", "error") == "error" for r in records):
        try:
            records += check.check_package_set(ps)     # names, declarations and visibility per module (DEL-07, DEL-10)
        except Exception as e:  # noqa: BLE001
            records = [{"code": "E-INT-000", "message": f"checker failure: {e!r}", "line": 1}]
        name_only = False
    codes = sorted({r["code"] for r in records if r.get("severity", "error") == "error"})
    # an execute fixture is statically an accept here; its run is judged by the backends (release_results.py); a
    # reject fixture names its code, or `codes` when it expects several
    want = sorted(expect.get("codes") or [expect.get("code")]) if expect["verdict"] == "reject" else []
    expected = "accept" if expect["verdict"] in ("accept", "execute") else "reject:" + ",".join(want)
    observed = "accept" if not codes else "reject:" + ",".join(codes)
    ok = (expected == observed) if expect["verdict"] in ("accept", "execute") else all(c in codes for c in want)
    if "warnings" in expect:
        ok = ok and sorted(r["code"] for r in records if r.get("severity") == "warning") == expect["warnings"]
    if ok and "records" in expect and pinned(records) != pinned(expect["records"]):
        ok = False
        print(f"     PKG-{name}: records differ from the pinned ones: {pinned(records)}")
    # `at` positions a reject: each `package/path.ft:LINE` (relative to conformance/packages) must carry a record of
    # an expected code, and every record of those codes must be at one of them
    at = expect.get("at", [])
    if at and expect["verdict"] == "reject":
        places = at_places(at)
        have = {(r.get("file"), r.get("line")) for r in records if r["code"] in want}
        ok = ok and places == have
        expected += " at " + ",".join(at)
        observed = expected if ok else observed + " at " + ",".join(f"{f}:{ln}" for f, ln in sorted(have, key=str))
    if ok and "onefile" in expect:
        # a module of this package checked on its own (D-51.8): both production CLIs must give, for the file,
        # the package check's findings for it plus the manifest-level records, and nothing else. Checked
        # alone, the file's imports resolve against nothing and the missing member is accepted silently.
        target = os.path.join(d, expect["onefile"])
        keep = (os.path.basename(expect["onefile"]), "project.yaml")
        kept = [r for r in records if os.path.basename(r.get("file", "")) in keep]
        # the package check stopped on another module's syntax error, so this file has no record of its own.
        # Both CLIs then report that the module was not name-checked (bin/fortis `package_file`).
        if not kept and any(str(r.get("code", "")).startswith("E-SYN") for r in records):
            kept = [diagnostics.make("E-NAM-001", resolve.NOT_NAME_CHECKED, "LANG-04-03", "project.yaml", 1, 1, {"name": "", "candidates": []})]
        elif not kept and name_only and ps is not None:
            # a sibling's name error skipped the type pass. The one-file check still type-checks this file
            # (bin/fortis `package_file`). A clean file stays an empty filter.
            try:
                typed = check.check_package_set(ps)
            except Exception as e:  # noqa: BLE001
                typed = [{"code": "E-INT-000", "message": f"checker failure: {e!r}", "line": 1, "file": "project.yaml"}]
            kept = [r for r in typed if os.path.basename(r.get("file", "")) in keep]
        onefile = pinned(kept)
        for who, cmd in (("fortis", [sys.executable, os.path.join(ROOT, "bin", "fortis")]),
                         ("fortisc", [os.path.join(ROOT, "compiler", "target", "release", "fortisc")])):
            got = subprocess.run(cmd + ["check", target, "--format", "json"], capture_output=True, text=True, cwd=ROOT, timeout=600, encoding="utf-8")
            one = [json.loads(line) for line in got.stdout.splitlines() if line.strip()]
            if pinned(one) != onefile:
                ok = False
                print(f"     PKG-{name}: {who} check {expect['onefile']} gives {pinned(one)}, the package check gives {onefile}")
    if ok and "runfile" in expect:
        # a file under src/ uses the package check and the package program (D-327)
        run_problems = judge_runfile(name, d, expect)
        if run_problems:
            ok = False
            print(f"     PKG-{name}: runfile: {run_problems[0]}")
    status = "PASS" if ok else "FAIL"
    result = {"id": f"PKG-{name}", "path": os.path.relpath(d, ROOT).replace(os.sep, "/"), "verdict": expect["verdict"], "codes": want or ([expect.get("code")] if expect.get("code") else []),
              "covers": expect.get("covers", []), "stage": "core", "packages": [], "status": status, "backend": "names", "commit": commit,
              "sha256": dir_hash(d), "command": "python3 -I conformance/tools/packages_check.py", "expected": expected, "observed": observed,
              # the results are committed: a message's paths are written relative to the repository root
              "diagnostics": [dict(r, message=committed_message(r["message"])) if isinstance(r.get("message"), str) else r
                              for r in records]}
    print(f"{status:4} PKG-{name:<20} expected {expected:<18} observed {observed}")
    return result, out, ok


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
