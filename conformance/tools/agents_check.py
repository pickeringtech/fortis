"""X-1416 (for review): `fortis agents` keeps every briefing current, and a briefing says only what the toolchain's other
tools say (the design's 3.8). The quick tier's `agents` step.

`python3 -I conformance/tools/agents_check.py [--json] [--cores N]`

1. **Goldens.** Each package of tests/cases/agents/packs.json gives, through `fortisc agents`, its golden
   tests/cases/agents/NAME.md byte for byte; a starter is the package `fortisc new starter` writes with its option.
   (`cargo test -p fortis-agents --test packs` holds the generator's library to the same goldens.)
2. **Committed packs.** Every tracked AGENTS.md that holds a part (a BEGIN fortis agents line outside a fence) is
   current: `fortisc agents --check --format json` of its package exits 0 with one `agents-check` record whose state is
   `current`, valid against reference/schemas/agents.schema.json. A starter's template is checked as the packages
   `fortisc new` writes from it, named `a`, `notes` and `a_much_longer_package_name`: its part is the template's
   with the name in place of `starter`, and every one must be current.
3. **The cross-check**, an independent reading in Python, as trace_check.py is for `fortis trace`: for each golden
   package, the part's Errors and Modules against `fortisc doc --model --private` (codes, names, modules, payloads,
   summaries, which modules are exported, and the authority each module's declarations take through a parameter or
   hold in a field), its Metrics against `fortis metrics --definitions --format json` (each counted schema, its
   version, family and labels), its Jobs against the same definition (each job and schedule its `job`
   record names, in the head's order), its Architecture against `fortisc view --architecture` (each layer's modules, each
   port and its adapters), and its Routes against `fortis openapi`'s document (each operation's method, template,
   `operationId` and `x-fortis-auth`, the statuses it answers, and its `failures:` map read back from its responses'
   `x-fortis-errors`), each read from the section whole (`--section NAME`, past its row cap).
4. **Its own test.** Faults planted in a golden's sections (an error's code, a module's authority, a counted schema's
   label, a route's handler and its status, a job's name) must each be caught by the cross-check of 3.

Work files are under build/agents-check/. With `--json`, one summary object."""
import argparse
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import diagnostics  # noqa: E402

FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc" + (".exe" if os.name == "nt" else ""))
FORTIS = os.path.join(ROOT, "bin", "fortis")
CASES = os.path.join(ROOT, "tests", "cases", "agents")
# golden packages `fortis metrics --definitions` cannot describe, with the open record that says why: their Metrics and
# Jobs rows are not cross-checked, and the step says so
NO_DEFINITION = {"dep_app": "D-2844 (a state that a dependency declares)"}
WORK = os.path.join(ROOT, "build", "agents-check")
SCHEMA = json.load(open(os.path.join(ROOT, "reference", "schemas", "agents.schema.json"), encoding="utf-8"))
NAMES = ("a", "notes", "a_much_longer_package_name")
# a starter's option, by its template folders (the base's first)
OPTIONS = {("program",): [], ("cli",): ["--cli"], ("web",): ["--web"], ("cli", "data"): ["--data"], ("cli", "data", "app"): ["--app"]}
# the kit's request context, which the host hands every route: no authority the package grants (fortis-agents' gather)
REQUEST_CONTEXT = {"RequestContext", "Logger", "TaskContext", "Queue"}
DEADLINE = 600


def run(args, cwd=ROOT):
    r = subprocess.run(args, cwd=cwd, capture_output=True, text=True, timeout=DEADLINE, encoding="utf-8")
    return r.returncode, r.stdout, r.stderr


# ---------------------------------------------------------------------------------------------------------------
# Reading a part

def cells(row):
    """A Markdown table row's cells, `\\|` read as `|`."""
    inner = row.strip()[1:]
    inner = inner[:-1] if inner.endswith("|") and not inner.endswith("\\|") else inner
    out, cur, i = [], "", 0
    while i < len(inner):
        if inner[i] == "\\" and inner[i + 1:i + 2] == "|":
            cur += "|"
            i += 2
            continue
        if inner[i] == "|":
            out.append(cur.strip())
            cur = ""
        else:
            cur += inner[i]
        i += 1
    out.append(cur.strip())
    return out


def table(text):
    """The rows of the first table in a section's text, each a list of cells, its header and rule left out."""
    rows = [l for l in text.split("\n") if l.startswith("|")]
    return [cells(r) for r in rows[2:]]


def code(cell):
    """The text of a cell that is one code span: `NoSuchNote` is NoSuchNote."""
    m = re.fullmatch(r"`([^`]*)`", cell.strip())
    return m.group(1) if m else cell.strip()


def said(cell, summary):
    """Whether a Says cell states the summary: `none` for none, else the summary, whole or cut and ended with `…`."""
    one = " ".join((summary or "").split())
    if not one:
        return cell == "none"
    if cell.endswith("…"):
        kept = cell[:-1]
        # a cut that closed an open code span adds its backtick
        return one.startswith(kept) or (kept.endswith("`") and one.startswith(kept[:-1]))
    return cell == one


def authority_names(cell):
    """The authority a Modules cell names: `` `main`: Console, FileSystem; other functions take X; `T` holds Y ``; what
    its `extend` blocks take is not stated (no card describes them, D-2842)."""
    cell = cell.split("; its `extend` blocks' methods: not stated")[0]
    if cell == "none" or cell.startswith("not stated"):
        return set()
    names = set()
    for part in cell.split("; "):
        rest = part.split(": ", 1)[1] if ": " in part and part.startswith("`") and "holds" not in part else part
        for lead in ("other functions take ", "functions take "):
            if rest.startswith(lead):
                rest = rest[len(lead):]
        if " holds " in rest:
            rest = rest.split(" holds ", 1)[1]
        names |= {n.strip() for n in rest.rstrip("…").split(",") if n.strip()}
    return names


# ---------------------------------------------------------------------------------------------------------------
# The cross-check: each section against the tool that states the same facts

def model_of(lines):
    records = [json.loads(l) for l in lines.splitlines() if l.startswith("{")]
    package = next(r for r in records if r["kind"] == "doc-package")
    modules = [r for r in records if r["kind"] == "doc-module"]
    entries = [r for r in records if r["kind"] == "doc-entry"]
    return package, modules, entries


def check_errors(section, model):
    """The Errors rows are the model's exported errors: code, name, module, payload and summary, every `errors` module's
    first, then in module path and source order."""
    package, modules, entries = model
    problems = []
    qualified = {m["module"]: m["qualified"] for m in modules}
    errors_module = lambda m: m == "errors" or m.endswith(".errors")
    want = [e for e in entries if e["declaration_kind"] == "error" and e["exported"] and e["member_of"] is None]
    want.sort(key=lambda e: (not errors_module(e["module"]), e["module"], e["start_line"]))
    rows = table(section) if section.startswith("### Errors") and "|" in section else []
    if len(rows) != len(want):
        return [f"errors: the part lists {len(rows)}, the model {len(want)}"]
    for row, e in zip(rows, want):
        card = (e.get("card") or {}).get("error") or {}
        name = e["name"] if errors_module(e["module"]) else f"{e['name']} (in `{qualified[e['module']]}`)"
        got = (code(row[0]), row[1].replace("`", ""), row[2], row[3])
        payload = f"`{card.get('payload')}`" if card.get("payload") else "none"
        if (got[0], got[1], got[2]) != (card.get("code"), name.replace("`", ""), payload) or not said(row[3], (e.get("doc") or {}).get("summary")):
            problems.append(f"errors: {got} is not {(card.get('code'), name, payload, (e.get('doc') or {}).get('summary'))}")
    return problems


def module_authority(entries, module):
    """The authority a module's declarations take through a parameter, or its types hold, as the model's cards state."""
    names = set()
    for e in entries:
        if e["module"] != module or not e.get("card"):
            continue
        for a in e["card"]["authority"]:
            via = a.get("via")
            if e["declaration_kind"] in ("func", "method") and via and not via.startswith("self.") and a["name"] not in REQUEST_CONTEXT:
                names.add(a["name"])
            elif e["declaration_kind"] in ("class", "enum"):
                names.add(a["name"])
    return names


def check_modules(section, model):
    """The Modules rows are the model's modules, in path order: which are exported, their summaries, and their authority."""
    package, modules, entries = model
    rows = table(section)
    want = sorted(modules, key=lambda m: m["module"])
    if [code(r[0].replace(" (exported)", "")) for r in rows] != [m["qualified"] for m in want]:
        return [f"modules: the part lists {[r[0] for r in rows]}, the model {[m['qualified'] for m in want]}"]
    problems = []
    for row, m in zip(rows, want):
        if row[0].endswith(" (exported)") != m["exported"]:
            problems.append(f"modules: {m['qualified']} exported is {m['exported']}")
        if not said(row[2], (m.get("doc") or {}).get("summary")):
            problems.append(f"modules: {m['qualified']} says {row[2]!r}")
        named, held = authority_names(row[1]), module_authority(entries, m["module"])
        if named != held and not (row[1].endswith("…") and named <= held | {""}):
            problems.append(f"modules: {m['qualified']} names authority {sorted(named)}, its cards {sorted(held)}")
        # a module that declares an `extend` block, whose methods no card describes, says that what it takes is not
        # stated (D-2842); no other module says so
        try:
            source = open(os.path.join(ROOT, m.get("file") or ""), encoding="utf-8").read()
        except OSError:
            source = ""
        extends = bool(re.search(r"^\s*(export\s+)?extend\s", source, flags=re.M))
        if extends != ("not stated" in row[1]):
            problems.append(f"modules: {m['qualified']} {'declares' if extends else 'declares no'} `extend` block, and its cell is {row[1]!r}")
    return problems


def check_metrics(section, definition):
    """The Metrics rows are the definition's counted families: schema, version, family and labels."""
    want = sorted((f["schema"], int(f["source"].rsplit(".v", 1)[1]), f["name"], tuple((l["field"], l["type"]) for l in f["labels"]))
                  for f in definition["metrics"] if "schema" in f)
    got = []
    for row in table(section):
        m = re.fullmatch(r"`(\w+)` v(\d+)", row[0])
        labels = () if row[2] == "none" else tuple(tuple(x.split(": ", 1)) for x in re.findall(r"`([^`]*)`", row[2]))
        got.append((m.group(1) if m else row[0], int(m.group(2)) if m else 0, code(row[1]), labels))
    return [] if sorted(got) == want else [f"metrics: the part counts {sorted(got)}, the definition {want}"]


UNITS = [("h", 3_600_000_000_000), ("min", 60_000_000_000), ("s", 1_000_000_000), ("ms", 1_000_000), ("us", 1_000), ("ns", 1)]


def nanoseconds(text):
    m = re.fullmatch(r"(\d+)(h|min|s|ms|us|ns)", text.strip())
    return int(m.group(1)) * dict(UNITS)[m.group(2)] if m else None


def literal(ns):
    """A duration as a literal writes it, its largest whole unit: 3600s is `1h`."""
    return next(f"{ns // size}{unit}" for unit, size in UNITS if ns >= size and ns % size == 0) if ns else "0ns"


def retry_said(aspect):
    """What the Jobs table says of a `@job(retry: {...})` aspect: `1 attempt`, or its shortest record and its meaning."""
    m = re.search(r"retry:\s*\{([^}]*)\}", aspect or "")
    fields = dict(re.findall(r"(\w+):\s*([\w.]+)", m.group(1))) if m else {}
    attempts = int(fields.get("attempts", "1"))
    if attempts <= 1:
        return "1 attempt"
    backoff, top = nanoseconds(fields.get("backoff", "1s")), nanoseconds(fields.get("maxBackoff", "10min"))
    written = [f"attempts: {attempts}"] + ([f"backoff: {literal(backoff)}"] if backoff != nanoseconds("1s") else []) \
        + ([f"maxBackoff: {literal(top)}"] if top != nanoseconds("10min") else [])
    if backoff >= top:
        means = f"{attempts} attempts, {literal(top)} apart"
    elif top != nanoseconds("10min"):
        means = f"{attempts} attempts, the wait doubling from {literal(backoff)} to at most {literal(top)}"
    else:
        means = f"{attempts} attempts, the wait doubling from {literal(backoff)}"
    return f"`{{ {', '.join(written)} }}`: {means}"


def fails_said(card):
    fails = (card or {}).get("fails") or {}
    if not fails.get("can_fail"):
        return "none"
    named = ", ".join(f"`{n}`" for n in fails.get("identities", []))
    if fails.get("open"):
        return f"{named}, and others" if named else "open"
    return named or "none"


def check_jobs(section, definition, model=None):
    """The Jobs rows are the jobs and schedules the definition's `job` record names (its `job` values, each one's
    module-qualified name, in the head's `jobs:` order): each row names the end of one, in the same order. With the
    documentation model, each row's Runs, Retry and Fails are its declaration's: a schedule's `every:` or `cron:`, a
    job's being enqueued, its `retry:`, and its card's failure set."""
    record = next((r for r in definition.get("records", []) if r.get("kind") == "job"), {})
    want = record.get("values", {}).get("job", [])
    want = want if isinstance(want, list) else []
    rows = table(section)
    got = [code(row[0]) for row in rows]
    if len(got) != len(want) or any(w != g and not w.endswith("." + g) for g, w in zip(got, want)):
        return [f"jobs: the part lists {got}, the definition {want}"]
    if model is None:
        return []
    problems = []
    entries = model[2]
    for row, qualified in zip(rows, want):
        name = code(row[0])
        found = [e for e in entries if e["declaration_kind"] in ("func", "method") and qualified.endswith("." + (f"{e['member_of']}.{e['name']}" if e.get("member_of") else e["name"]))
                 and qualified.startswith(f"{model[0]['name']}.{e['module']}.")]
        if len(found) != 1:
            continue  # a dependency's job: the model of this package does not hold its card
        e = found[0]
        aspect = next((a for a in e.get("aspects") or [] if a.startswith(("@job", "@schedule"))), "")
        every = re.search(r"every:\s*([\w.]+)", aspect)
        cron = re.search(r'cron:\s*"([^"]*)"', aspect)
        runs = f"every {literal(nanoseconds(every.group(1)))}, UTC" if every else f"cron `{cron.group(1)}`, UTC" if cron else None
        if (runs is None and not row[1].startswith("when enqueued")) or (runs is not None and row[1] != runs):
            problems.append(f"jobs: {name} runs {row[1]!r}, its declaration {aspect!r}")
        if aspect.startswith("@schedule") != (row[2] == "none"):
            problems.append(f"jobs: {name}'s payload is {row[2]!r}, and it is {'a schedule' if aspect.startswith('@schedule') else 'a job'}")
        if row[3] != retry_said(aspect):
            problems.append(f"jobs: {name}'s retry is {row[3]!r}, its declaration's {retry_said(aspect)!r}")
        if row[4] != fails_said(e.get("card")):
            problems.append(f"jobs: {name} fails {row[4]!r}, its card {fails_said(e.get('card'))!r}")
    return problems


def check_architecture(section, view, package, root_modules):
    """The Architecture rows are `view --architecture`'s layers and ports."""
    layers, ports, root, held = {}, [], None, {}
    current = None
    for line in view.splitlines()[1:]:
        m = re.match(r"\s{2}(domain|application|adapters)\s+(\S+)\s+(.*)$", line)
        if m:
            current = m.group(2) if m.group(2) not in root_modules else f"{package}.{m.group(2)}"
            layers.setdefault(m.group(1), []).append(current)
            if m.group(3).startswith("holds "):
                held.setdefault(m.group(1), set()).update(n.strip() for n in m.group(3)[len("holds "):].split(","))
            continue
        m = re.match(r"\s{4}port (\w+) <- (.*)$", line)
        if m:
            adapters = sorted(re.findall(r"(\S+)\.(\w+) \(", m.group(2)))
            # a module of the package is written short of its name; a dependency's whole
            ports.append((m.group(1), current, [(c, f"{package}.{mod}" if mod in root_modules else mod) for mod, c in adapters]))
            continue
        m = re.match(r"\s{2}root\s+(\S+)", line)
        if m:
            root = f"{package}.{m.group(1)}"
    problems = []
    rows = table(section)
    got = {r[0]: [code(x.split(" (from ")[0]) for x in r[1].split(", ")] if r[1] != "none" else [] for r in rows}
    for layer in ("domain", "application", "adapters"):
        if got.get(layer, []) != layers.get(layer, []):
            problems.append(f"architecture: {layer} is {got.get(layer)} in the part, {layers.get(layer)} in the view")
    # what each layer's types hold: the names after `holds` in its Authority cell are the view's
    for r in rows:
        if r[0] in ("domain", "application", "adapters"):
            said_held = {n.strip().rstrip("…") for part in re.findall(r"holds ([^;|]+)", r[2]) for n in part.split(",")}
            if said_held != held.get(r[0], set()):
                problems.append(f"architecture: {r[0]} holds {sorted(said_held)} in the part, {sorted(held.get(r[0], set()))} in the view")
    if got.get("root") != ([root] if root else []):
        problems.append(f"architecture: root is {got.get('root')} in the part, {root} in the view")
    said_ports = []
    for line in section.splitlines():
        m = re.fullmatch(r"`(\w+)` \(`([\w.]+)`\) is implemented by (.*)\.", line)
        if m:
            said_ports.append((m.group(1), m.group(2), sorted((c, mod) for c, mod in re.findall(r"`(\w+)` \(`([\w.]+)`\)", m.group(3)))))
        m = re.fullmatch(r"`(\w+)` \(`([\w.]+)`\) has no adapter\.", line)
        if m:
            said_ports.append((m.group(1), m.group(2), []))
    if sorted(said_ports) != sorted((n, m, sorted(a)) for n, m, a in ports):
        problems.append(f"architecture: the part's ports {said_ports}, the view's {ports}")
    return problems


def access_of(cell):
    """The rule and the scopes an Access cell names: `` `Rule.Role("a")`, scopes `x:read`, caller `C`; 5s ``."""
    head = cell.split("; ")[0]
    if head.startswith("anyone"):
        return None, []
    rule = re.match(r"`([^`]+)`", head)
    scopes_at = head.find("scopes ")
    scopes = [] if scopes_at < 0 else re.findall(r"`([^`]+)`", head[scopes_at:].split(", caller ")[0])
    return (rule.group(1).replace("\\|", "|") if rule and not head.startswith("scopes ") else None), scopes


def check_routes(section, document):
    """The Routes rows are the document's operations of the head's own routes: method, template and operationId; the
    `auth:` rule (`x-fortis-auth`) and the `scopes:` (each alternative of `security` lists them), and that a route with
    neither needs no caller (no `security`); each status Answers names among the operation's responses; and each
    `failures:` entry read back from its status's response, whose `x-fortis-errors` names the error, or whose problem's
    `code` lists a code the part gives unnamed."""
    ops = {(method.upper(), path): op for path, item in document.get("paths", {}).items() for method, op in item.items()
           if isinstance(op, dict) and op.get("operationId") not in ("health", "ready", "metrics")}
    rows = table(section)
    got = sorted((code(r[0]).partition(" ")[0], code(r[0]).partition(" ")[2], code(r[1])) for r in rows)
    want = sorted((m, p, op.get("operationId")) for (m, p), op in ops.items())
    if got != want:
        return [f"routes: the part's {got}, the document's {want}"]
    problems = []
    for row in rows:
        method, _, template = code(row[0]).partition(" ")
        op = ops[(method, template)]
        responses = op.get("responses", {})
        rule, scopes = access_of(row[2])
        if rule != op.get("x-fortis-auth"):
            problems.append(f"routes: {method} {template}'s rule is {rule!r}, the document's {op.get('x-fortis-auth')!r}")
        security = op.get("security") or []
        listed = sorted(next(iter(security[0].values()), [])) if security else []
        if bool(security) != (rule is not None or bool(scopes)):
            problems.append(f"routes: {method} {template} {'needs' if security else 'needs no'} caller in the document")
        if sorted(scopes) != listed:
            problems.append(f"routes: {method} {template}'s scopes are {scopes}, the document's {listed}")
        for status in re.findall(r"\b(\d{3})\b", row[4]):
            if status not in responses:
                problems.append(f"routes: {method} {template} answers {status}, which the document does not")
        mapped = [] if row[5] == "none" else re.findall(r"`([\w.]+)` (\d{3})", row[5])
        for name, status in mapped:
            answer = responses.get(status, {})
            if "." in name:
                codes = [c for media in answer.get("content", {}).values() for c in media.get("schema", {}).get("properties", {}).get("code", {}).get("enum", [])]
                if name not in codes:
                    problems.append(f"routes: {method} {template} maps {name} to {status}, whose problem the document does not give that code")
            elif name not in answer.get("x-fortis-errors", {}).values():
                problems.append(f"routes: {method} {template} maps {name} to {status}, which the document's {status} does not name")
    return problems


def check_boundaries(section, document, model):
    """The Boundaries rows: a route's are the document's coerced parameters (`x-fortis-coercion` on the operation's
    answers names each parameter's coercion); a job's are its declaration's `coerced by`, as its card's head writes it."""
    package, modules, entries = model
    want = set()
    for path, item in document.get("paths", {}).items():
        for method, op in item.items():
            if not isinstance(op, dict):
                continue
            for answer in op.get("responses", {}).values():
                for parameter, function in (answer.get("x-fortis-coercion") or {}).items():
                    want.add((f"{method.upper()} {path}", parameter, function.rsplit(".", 1)[-1]))
    for e in entries:
        head = (e.get("card") or {}).get("head") or e.get("head") or ""
        if e["declaration_kind"] in ("func", "method") and any(a.startswith(("@job", "@schedule")) for a in e.get("aspects") or []):
            name = f"{e['member_of']}.{e['name']}" if e.get("member_of") else e["name"]
            for parameter, coercion in re.findall(r"(\w+): [^,()]+? coerced by (\w+)", head):
                want.add((name, parameter, coercion))
    got = set()
    for r in table(section):
        at = code(r[0]).replace("\\|", "|")
        got.add((at.split(".", 1)[-1] if " " not in at and at.count(".") > 1 else at, code(r[1]), code(r[4]).rsplit(".", 1)[-1]))
    return [] if got == want else [f"boundaries: the part's {sorted(got)}, the document's and the cards' {sorted(want)}"]


def check_summary(section, model):
    """The summary's Authority line names, for the state, what the state's card holds, when the model has its class:
    the head's state written `module.Name` or `Name`, in one module of the package."""
    package, modules, entries = model
    m = re.search(r"the state `([\w.]+)` holds: (no authority|.*?)\.(?=\s|$)", section)
    if not m:
        return []
    written, said = m.group(1), m.group(2)
    module, _, name = written.rpartition(".")
    found = [e for e in entries if e["declaration_kind"] in ("class", "enum") and e["name"] == name and not e.get("member_of")
             and (not module or e["module"] == module)]
    if len(found) != 1:
        return []
    held = {a["name"] for a in (found[0].get("card") or {}).get("authority", [])}
    named = set() if said == "no authority" else {re.sub(r" \(.*\)$", "", x.strip()) for x in re.split(r", (?![^(]*\))", said)}
    return [] if named == held else [f"summary: the state `{written}` holds {sorted(named)} in the part, {sorted(held)} in its card"]


# ---------------------------------------------------------------------------------------------------------------
# The steps

def rows():
    return json.load(open(os.path.join(CASES, "packs.json"), encoding="utf-8"))


def starter(layers, name, where):
    """The package `fortisc new NAME` writes for these template folders, in `where`."""
    os.makedirs(where, exist_ok=True)
    shutil.rmtree(os.path.join(where, name), ignore_errors=True)
    status, _, err = run([FORTISC, "new", name] + OPTIONS[tuple(layers)], cwd=where)
    if status != 0:
        raise RuntimeError(f"fortisc new {name} {' '.join(OPTIONS[tuple(layers)])}: {err.strip()[-300:]}")
    return os.path.join(where, name)


def package_of(row):
    i = row["input"]
    if "starter" in i:
        return starter(i["starter"], "starter", os.path.join(WORK, "goldens", row["name"]))
    return os.path.join(ROOT, i["package"])


def golden(row):
    """1, 3 and 4 for one golden package: (problems, counts)."""
    problems, counts = [], {"goldens": 1}
    name = row["name"]
    try:
        pkg = package_of(row)
    except RuntimeError as e:
        return [f"{name}: {e}"], counts
    application = ["--application", row["input"]["application"]] if row["input"].get("application") else []
    status, part, err = run([FORTISC, "agents", pkg] + application)
    want = open(os.path.join(CASES, row["expect"]["golden"]), encoding="utf-8").read()
    if status != 0 or part != want:
        problems.append(f"{name}: `fortisc agents` is not the golden (exit {status}): {err.strip()[-200:]}")
        return problems, counts
    counts["goldens equal"] = 1
    sections = {}
    for s in ("summary", "errors", "modules", "architecture", "metrics", "routes", "jobs", "boundaries"):
        status, text, _ = run([FORTISC, "agents", pkg, "--section", s] + application)
        if status == 0 and text.startswith("### "):
            sections[s] = text
    status, lines, err = run([FORTISC, "doc", "--model", "--private", pkg])
    if status != 0:
        return problems + [f"{name}: fortisc doc --model: exit {status}: {err.strip()[-200:]}"], counts
    model = model_of(lines)
    checks = [("errors", lambda t: check_errors(t, model)), ("modules", lambda t: check_modules(t, model)), ("summary", lambda t: check_summary(t, model))]
    if ("metrics" in sections or "jobs" in sections) and name in NO_DEFINITION:
        counts[f"skipped {name}'s metrics and jobs: {NO_DEFINITION[name]}"] = 1
    elif "metrics" in sections or "jobs" in sections:
        status, out, err = run([sys.executable, "-I", FORTIS, "metrics", "--definitions", pkg, "--format", "json"])
        if status == 0:
            definition = json.loads(out)
            if "metrics" in sections:
                checks.append(("metrics", lambda t: check_metrics(t, definition)))
            if "jobs" in sections:
                checks.append(("jobs", lambda t: check_jobs(t, definition, model)))
        else:
            problems.append(f"{name}: fortis metrics --definitions: exit {status}: {err.strip()[-200:]}")
    if "architecture" in sections:
        status, view, err = run([FORTISC, "view", "--architecture", pkg])
        roots = {m["module"] for m in model[1]}
        checks.append(("architecture", lambda t: check_architecture(t, view, model[0]["name"], roots)))
    if "routes" in sections or "boundaries" in sections:
        status, out, err = run([FORTISC, "openapi", pkg] + application)
        if status == 0:
            document = json.loads(out)
            if "routes" in sections:
                checks.append(("routes", lambda t: check_routes(t, document)))
            if "boundaries" in sections:
                checks.append(("boundaries", lambda t: check_boundaries(t, document, model)))
        elif "routes" in sections:
            problems.append(f"{name}: fortisc openapi: exit {status}: {err.strip()[-200:]}")
        else:
            checks.append(("boundaries", lambda t: check_boundaries(t, {}, model)))
    for s, judge in checks:
        found = judge(sections.get(s, "### Errors\n\nNone: no module exports an error.\n" if s == "errors" else ""))
        counts[f"{s} checked"] = 1
        problems += [f"{name}: {p}" for p in found]
    # 4. faults planted in its sections are each caught
    for s, fault in planted(sections):
        judge = dict(checks).get(s)
        if judge and fault != sections[s]:
            counts["faults planted"] = counts.get("faults planted", 0) + 1
            if judge(fault):
                counts["faults caught"] = counts.get("faults caught", 0) + 1
            else:
                problems.append(f"{name}: a fault planted in {s} was not caught")
    return problems, counts


def planted(sections):
    """Each section with one fault: an error's code, a module's authority, a counted label, a route's handler."""
    out = []
    if "errors" in sections:
        out.append(("errors", re.sub(r"^\| `([^`]+)`", lambda m: f"| `{m.group(1)}_planted`", sections["errors"], count=1, flags=re.M)))
    if "modules" in sections:
        m = re.search(r"^(\| `[^`]+`(?: \(exported\))? \| )([^|]+)( \|)", sections["modules"], flags=re.M)
        if m:
            planted_cell = "`main`: Network" if m.group(2) == "none" or m.group(2).startswith("not stated") else "none"
            out.append(("modules", sections["modules"][:m.start(2)] + planted_cell + sections["modules"][m.end(2):]))
    if "metrics" in sections:
        out.append(("metrics", re.sub(r": Bool`", ": Int`", sections["metrics"], count=1)))
    if "routes" in sections:
        out.append(("routes", re.sub(r"^(\| `\w+ [^`]+` \| `)", r"\1Planted.", sections["routes"], count=1, flags=re.M)))
        out.append(("routes", re.sub(r"^(\|[^|]*\|[^|]*\|[^|]*\|[^|]*\| )(\d{3})", r"\g<1>299", sections["routes"], count=1, flags=re.M)))
    if "routes" in sections and "scopes `" in sections["routes"]:
        out.append(("routes", re.sub(r"scopes `[^`]+`", "scopes `planted:scope`", sections["routes"], count=1)))
    if "jobs" in sections:
        out.append(("jobs", re.sub(r"^\| `([^`]+)`", r"| `\1Planted`", sections["jobs"], count=1, flags=re.M)))
        out.append(("jobs", re.sub(r"^(\| `[^`]+` \| [^|]+ \| [^|]+ \| )[^|]+( \|)", r"\g<1>`{ attempts: 99 }`: 99 attempts\2", sections["jobs"], count=1, flags=re.M)))
        out.append(("jobs", re.sub(r"^(\| `[^`]+` \| [^|]+ \| [^|]+ \| [^|]+ \| )[^|]+( \|)", r"\g<1>`Planted`\2", sections["jobs"], count=1, flags=re.M)))
    if "boundaries" in sections:
        out.append(("boundaries", re.sub(r"^(\| `[^`]+` \| `)(\w+)`", r"\1\2Planted`", sections["boundaries"], count=1, flags=re.M)))
    if "summary" in sections and re.search(r"the state `[\w.]+` holds: [A-Z]", sections["summary"]):
        out.append(("summary", re.sub(r"(the state `[\w.]+` holds: )([A-Z]\w*)", r"\1Planted", sections["summary"], count=1)))
    return out


def tracked_packs():
    """Every tracked AGENTS.md that holds a part outside a fence, by its folder. In a tree that is not a git checkout
    (a plain download, or the public tree as CI checks it), every AGENTS.md outside build output, as the hygiene check
    reads such a tree: git answered nothing there, and the step failed on finding no part (1.1.0-rc.1)."""
    import hygiene_check
    files = hygiene_check.git_files()
    if files is None:
        files = hygiene_check.walked_files()
    found = []
    for rel in sorted(p for p in files if p == "AGENTS.md" or p.endswith("/AGENTS.md")):
        text = open(os.path.join(ROOT, rel), encoding="utf-8").read()
        fence = None
        for line in text.split("\n"):
            m = re.match(r" {0,3}(`{3,}|~{3,})(.*)$", line.rstrip("\r"))
            if fence is not None:
                if m and m.group(1)[0] == fence[0] and len(m.group(1)) >= len(fence) and not m.group(2).strip():
                    fence = None
            elif m and not (m.group(1)[0] == "`" and "`" in m.group(2)):
                fence = m.group(1)
            elif line.strip().startswith("<!-- BEGIN fortis agents"):
                found.append(os.path.dirname(rel))
                break
    return found


def committed(folder):
    """2 for one folder whose AGENTS.md holds a part: (problems, counts)."""
    problems, counts = [], {}
    template = os.path.relpath(folder, "reference/templates") if folder.startswith("reference/templates/") else None
    if template is not None:
        layers = next(k for k in OPTIONS if k[-1] == template)
        targets = [starter(layers, n, os.path.join(WORK, "starters", template)) for n in NAMES]
    else:
        targets = [os.path.join(ROOT, folder)]
    for pkg in targets:
        status, out, err = run([FORTISC, "agents", "--check", "--format", "json", pkg])
        counts["packs"] = counts.get("packs", 0) + 1
        records = [json.loads(l) for l in out.splitlines() if l.startswith("{")]
        record = records[0] if len(records) == 1 else {}
        invalid = diagnostics.schema_errors(record, SCHEMA)
        if status != 0 or record.get("state") != "current" or invalid:
            problems.append(f"{os.path.relpath(pkg, ROOT)}: not current (exit {status}, {record.get('state')}): {invalid or record.get('diff', '')[:300] or err.strip()[-200:]}")
        else:
            counts["packs current"] = counts.get("packs current", 0) + 1
    return problems, counts


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--cores", type=int, default=int(os.environ.get("FORTIS_JOBS", "0") or 0) or os.cpu_count() or 1)
    a = ap.parse_args(argv)
    if not os.path.exists(FORTISC):
        print(f"agents check: build the production toolchain first ({os.path.relpath(FORTISC, ROOT)})", file=sys.stderr)
        return 2
    shutil.rmtree(WORK, ignore_errors=True)
    problems, counts = [], {}
    jobs = [(golden, r) for r in rows()] + [(committed, f) for f in tracked_packs()]
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, a.cores)) as pool:
        for found, c in pool.map(lambda job: job[0](job[1]), jobs):
            problems += found
            for k, v in c.items():
                counts[k] = counts.get(k, 0) + v
    if not counts.get("faults planted") or counts.get("faults caught") != counts.get("faults planted"):
        problems.append(f"its own test: {counts.get('faults caught', 0)} of {counts.get('faults planted', 0)} planted faults caught")
    if not counts.get("packs"):
        problems.append("no tracked AGENTS.md holds a part")
    ok = not problems
    for p in problems:
        print(f"FAIL {p}", file=sys.stderr)
    skipped = sorted(k[len("skipped "):] for k in counts if k.startswith("skipped "))
    counts = {k: v for k, v in counts.items() if not k.startswith("skipped ")}
    summary = {"kind": "agents-check-summary", "ok": ok, "counts": dict(sorted(counts.items())), "problems": problems,
               "skipped": skipped}
    if a.json:
        print(json.dumps(summary))
    else:
        print(f"agents check: {json.dumps(summary['counts'])}" + "".join(f"; skipped {s}" for s in summary["skipped"]))
        print("agents check: " + ("OK" if ok else "FAILED"))
    return 0 if ok else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
