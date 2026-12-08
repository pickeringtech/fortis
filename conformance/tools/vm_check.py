"""The development VM against the definitional interpreter (DEL-35).

Runs every `// execute:` fixture on the VM (`fortisc vm`: the typed IR of fortis-mir executed by fortis-vm) and
compares, fixture by fixture, what the interpreter observed (conformance/execution/results.json, written by
execute_check.py): the console lines and final `fail:`/`defect:` marker, the `execute-trace` marker when the
fixture has one, and the kinds and codes of the records the run emitted. Each fixture is classified by the
features it uses; the G1 subset (the delivery plan's subsets table) excludes defer, async, scope, pools, host
capabilities other than the console, codecs, defects, kit modules and other packages. The subsets table is a
maintainers' planning file, so the check also keeps a public copy of it, conformance/subsets.json, and a checkout
without the plan reads the copy.

  python3 -I conformance/tools/vm_check.py [--json] [-v]"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import hostcmd  # noqa: E402  (a corpus in batches Windows' command line takes; D-2218)
# the corpus reads captured values, so it runs under the permit-all telemetry plan (Language Reference 15; D-25)
os.environ.setdefault("FORTIS_TELEMETRY", "permit-all")
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
# the public copy of the delivery plan's subsets table (planning.mirrored keeps it equal to the plan's)
SUBSETS_COPY = "conformance/subsets.json"

FEATURES = [
    ("defer", re.compile(r"^\s*defer\b", re.M)),
    ("async", re.compile(r"\basync\b|\bawait\b|\bTask\[")),
    ("scope", re.compile(r"^\s*scope\s+\w+", re.M)),
    ("pools", re.compile(r"\blaunch(Parallel|Blocking)?\(")),
    ("host", re.compile(r"\bcaps\.(fileSystem|network|clock|random|environment|process|supervisor|secretAccess|rawSql)\b|\b(FileSystem|Network|Clock|Random|Environment|Process|RawSql|Path)\b")),
    ("codec", re.compile(r"\.(toText|toBytes|fromText|fromBytes)\(")),
    ("defects", re.compile(r"\binjectDefect\b|defect:")),
    # a kit module imported, or the Runtime host kit's `application` head, which imports its modules (Platform 2.3)
    ("kit", re.compile(r"^import\s+fortis\.(?!(prelude|text|collections|numeric|time|money|host)\b)|^(export\s+)?application\s+\w", re.M)),
    ("package", re.compile(r"^import\s+(?!fortis\.)\w", re.M)),
]


def code_only(src: str) -> str:
    return "\n".join(l.split("//")[0] for l in src.split("\n"))


def features(src: str) -> list:
    body = code_only(src)
    out = [n for n, rx in FEATURES if rx.search(body if n != "defects" else src)]
    # the kernel's defined behaviour for an unavailable kit (a `dynamic:kit not available` failure) is
    # itself G1 behaviour: such a fixture does not use the kit
    if "kit" in out and re.search(r"^// execute: dynamic:kit not available", src, re.M):
        out.remove("kit")
    return out


def data_execute(src):
    """The data kit's executable corpus is required beyond the historical G1 subset."""
    return bool(re.search(r"^//\s*execute:", src, re.M) and
                re.search(r"^import\s+fortis\.data(?:\.|\s|$)", src, re.M))


def audit_execute(src):
    """Audit-record fixtures are required even when they need host capabilities."""
    return bool(re.search(r"^//\s*execute:", src, re.M) and
                re.search(r"^//\s*audit-records: exact\s*$", src, re.M))


def g1_subset(tool="vm"):
    """The features the G1 subset excludes, from the delivery plan's subsets table (a maintainers' planning file)
    or its public copy. With neither, none: every fixture is then judged, a superset of G1."""
    sys.path.insert(0, HERE)
    import planning
    path = planning.mirrored(planning.SUBSETS, SUBSETS_COPY, tool, "the G1 subset restriction (every fixture is judged, none excluded)")
    if not path:
        return set()
    sub = json.load(open(path, encoding="utf-8"))
    return set(sub["G1"]["excluded features"])


def marked_tests(path):
    """An execute fixture asks the harness to run its tests (`// tests: run`). The user-facing `vm` and
    `native` commands do not read that comment (D-326): a comment must not stop `main`. The harness passes
    `--tests` only for an execute fixture. An accept program that mentions the marker still runs `main`,
    which is what parity and the native accept batch compare."""
    try:
        text = open(path if os.path.isabs(path) else os.path.join(ROOT, path), encoding="utf-8").read()
    except OSError:
        return False
    lines = [line.lstrip() for line in text.splitlines()]
    return any(line.startswith("// tests: run") for line in lines) and any(line.startswith("// execute:") for line in lines)


def run_env(cmd, env=None):
    """The environment of `fortisc cmd` (None: this process's own). Each program `fortisc native` runs gets its own
    deadline, `NATIVE_DEADLINE` seconds unless the caller's environment sets one, so a program that never ends is
    stopped and reported by name rather than holding the batch (D-1832)."""
    if cmd != "native":
        return env
    env = dict(os.environ if env is None else env)
    env.setdefault("FORTIS_NATIVE_DEADLINE", str(NATIVE_DEADLINE))
    return env


# seconds each corpus program's native run may take: corpus programs end in seconds, so this bounds a hang (D-1832)
# well above a loaded machine's run
NATIVE_DEADLINE = 300


def run_split(cmd, paths, env=None, timeout=7200):
    """`fortisc cmd` on `paths`. Fixtures carrying the harness marker are a second invocation with `--tests`."""
    if not paths:
        return ""
    tests = [p for p in paths if marked_tests(p)]
    rest = [p for p in paths if p not in tests]
    kw = dict(capture_output=True, text=True, encoding="utf-8", cwd=ROOT, timeout=timeout)
    env = run_env(cmd, env)
    if env is not None:
        kw["env"] = env
    out = []
    if rest:
        out.append(hostcmd.run_batches([FORTISC, cmd], rest, **kw).stdout)
    if tests:
        out.append(hostcmd.run_batches([FORTISC, cmd, "--tests"], tests, **kw).stdout)
    return "".join(out)


def in_parts(items, jobs):
    """`items` in at most `jobs` consecutive parts of near-equal length, in order."""
    jobs = max(1, min(jobs, len(items)))
    n = -(-len(items) // jobs) if items else 1
    return [items[i:i + n] for i in range(0, len(items), n)]


def run_parts(cmd, paths, jobs, env=None, timeout=7200):
    """run_split over `paths` in `jobs` consecutive parts at once (threads; conformance/tools/parallel.py), their
    outputs joined in the parts' order. fortisc runs each program of a run on its own, so a program's `=== PATH`
    section is the one a single run gives. Not for `native`, whose builds share a crate directory per file name."""
    if cmd == "native" or jobs <= 1 or len(paths) < 2:
        return run_split(cmd, paths, env=env, timeout=timeout)
    import parallel
    return "".join(parallel.run_all(lambda part: run_split(cmd, part, env=env, timeout=timeout), in_parts(paths, jobs), jobs))


def timing_problems(records, string_fields=False):
    """R3: independently require integer nanoseconds, without comparing execution-dependent values.

    The VM's development record format represents every field as text; native and interpreter JSON retain
    number types. Reject absent or malformed values even if both backends made the same omission.
    """
    problems = []
    for rec in records:
        if rec.get("kind") != "observation-frame":
            continue
        for field in ("start", "duration"):
            value = rec.get(field)
            valid = (isinstance(value, str) and value.isascii() and value.isdigit()) if string_fields else type(value) is int and value >= 0
            if not valid:
                problems.append(f"observation-frame {field}: expected non-negative integer nanoseconds")
    return problems


def observation_outcomes(records):
    """Compare the owning activation and its final outcome, not execution-dependent times (D-1393)."""
    return [(r.get("schema"), r.get("function"), r.get("outcome"))
            for r in records if r.get("kind") == "observation-frame"]


def failures(records):
    """Complete failure records, including origin and disposition (D-711)."""
    return [r for r in records if r.get("kind") == "runtime-failure"]


def audits(records):
    """Compare audit contents; each process keys its own secret fingerprints (Platform 8.1)."""
    result = []
    fingerprints = {}
    for r in records:
        if r.get("kind") != "audit": continue
        secret = r.get("secret", "")
        valid = re.fullmatch(r"Secret\([0-9a-f]{8}\)", secret) is not None
        fingerprint = fingerprints.setdefault(secret, len(fingerprints)) if valid else secret
        result.append((r.get("event"), r.get("at"), valid, fingerprint))
    return result


def ordered_record_problems(source, records):
    """Opt-in full ordered assertions, including logs and fields, for weave regressions."""
    if '// records: ordered' not in source:
        return []
    from execute_check import REPORTS, reports_match
    wanted = REPORTS.search(source)
    actual = []
    for record in records:
        if record.get('kind') == 'executor-trace':
            continue
        record = dict(record)
        if isinstance(record.get('fields'), str):
            fields = record['fields']
            record['fields'] = json.loads(fields) if fields.startswith('{') else dict(
                pair.split('=', 1) for pair in fields.split(',') if '=' in pair)
        actual.append(record)
    return [] if wanted and reports_match(wanted.group(1), actual) else [f"ordered records differ: {actual!r}"]


def main(argv):
    verbose = "-v" in argv
    interp = {r["path"]: r for r in json.load(open(os.path.join(ROOT, "conformance", "execution", "results.json"), encoding="utf-8"))["results"]}
    paths = sorted(interp)
    import parallel
    # the programs run on the VM in consecutive parts at once (`--jobs N`, by default the gate's FORTIS_JOBS)
    out = run_parts("vm", paths, parallel.jobs([a for a in argv if a != "-v"]), timeout=3600)
    vm, cur = {}, None
    for line in out.splitlines():
        if line.startswith("=== "):
            cur = line[4:]
            vm[cur] = {"observed": None, "trace": "", "records": [], "failures": []}
        elif line.startswith("observed: "):
            vm[cur]["observed"] = line[len("observed: "):]
        elif line.startswith("trace: "):
            vm[cur]["trace"] = line[len("trace: "):]
        elif line.startswith("record: "):
            rec = dict(kv.split("=", 1) for kv in line[len("record: "):].split("; ") if "=" in kv)
            vm[cur]["records"].append(rec)
        elif line.startswith("failure-record: "):
            vm[cur]["failures"].append(json.loads(line[len("failure-record: "):]))
    excluded = g1_subset()
    rows = []
    for p in paths:
        src = open(os.path.join(ROOT, p), encoding="utf-8").read()
        feats = features(src)
        tests = re.search(r"^//\s*tests:\s*run", src, re.M) is not None
        r = interp[p]
        v = vm.get(p, {"observed": "missing", "trace": "", "records": []})
        problems = ordered_record_problems(src, v["records"])
        want = r["observed"]
        if v["observed"] != want:
            problems.append(f"output: interpreter {want!r}, VM {v['observed']!r}")
        tm = re.search(r"^//\s*execute-trace:\s*(.*)$", src, re.M)
        if tm and v["trace"] != tm.group(1).strip():
            problems.append(f"trace: expected {tm.group(1).strip()!r}, VM {v['trace']!r}")
        kinds = ("runtime-failure", "defect", "observation-frame", "observation-event", "test-result", "buffer-overflow")
        key = lambda x: (x.get("kind"), x.get("code", x.get("class", x.get("status", x.get("dropped", "")))))
        problems.extend("interpreter " + p for p in timing_problems(r.get("reports", [])))
        problems.extend("VM " + p for p in timing_problems(v["records"], string_fields=True))
        if observation_outcomes(r.get("reports", [])) != observation_outcomes(v["records"]):
            problems.append("observation activation/outcome differs")
        ir = [key(x) for x in r.get("reports", []) if x.get("kind") in kinds]
        vr = [key(x) for x in v["records"] if x.get("kind") in kinds]
        ir = [(k, str(c)) for k, c in ir]
        vr = [(k, str(c)) for k, c in vr]
        if audits(r.get("reports", [])) != audits(v["records"]):
            problems.append(f"audit records: interpreter {audits(r.get('reports', []))}, VM {audits(v['records'])}")
        if ir != vr:
            problems.append(f"records: interpreter {ir}, VM {vr}")
        if "// failure-records: exact" in src and failures(r.get("reports", [])) != v.get("failures", []):
            problems.append(f"whole failures: interpreter {failures(r.get('reports', []))}, VM {v.get('failures', [])}")
        g1 = not (set(feats) & excluded)
        rows.append({"path": p, "features": feats, "g1": g1, "data": data_execute(src), "audit": audit_execute(src), "tests": tests, "agree": not problems, "problems": problems})
    g1rows = [x for x in rows if x["g1"]]
    for x in rows:
        if not x["agree"] and (verbose or x["g1"] or x["data"] or x["audit"]):
            print(f"{'G1 ' if x['g1'] else '   '}DISAGREE {x['path']} [{', '.join(x['features'])}]")
            for pr in x["problems"]:
                print(f"      {pr[:300]}")
    print(f"\nexecute fixtures: {len(rows)}, {sum(x['agree'] for x in rows)} agree")
    print(f"G1 subset: {len(g1rows)} fixtures, {sum(x['agree'] for x in g1rows)} agree, {sum(not x['agree'] for x in g1rows)} disagree")
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build", "vm"), exist_ok=True)
        json.dump({"rows": rows}, open(os.path.join(ROOT, "build", "vm", "results.json"), "w", encoding="utf-8", newline=""), indent=1)
    return 0 if all(x["agree"] for x in rows if x["g1"] or x["data"] or x["audit"]) else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
