#!/usr/bin/env python3
"""The monitoring kit, checked without running Grafana, Prometheus or a collector (Platform 6.8; PLAT-06-14, PLAT-06-15;
X-1412).

    python3 -I conformance/tools/monitoring_check.py [--json] [--report FILE] [--write]

For the v0.5 shop, the v0.3.1 orders service and the v0.7 quotes service:

1. **Golden files.** Each package's definition is derived (under toolchain 1.1.0, as the definition's own goldens
   are) and its six files generated twice; the two runs are equal byte for byte, and equal to
   tests/cases/telemetry/kit/<name>/. `--write` writes them there instead (after a deliberate change).
2. **The query check on its own output.** Every golden file passes `fortis metrics --check` with no record, and each
   mutated copy (a metric misspelt, a label renamed, a route value changed, a generated file edited, a stale header
   kept) gives exactly its one expected record.
3. **Structure.** Each dashboard is valid against Grafana's dashboard JSON Schema and each target against Grafana's
   Prometheus query schema, both vendored unchanged with their source and SHA-256 in conformance/telemetry/grafana/
   (the step refuses to run if a digest differs); and, beyond the schema: `schemaVersion` 39, unique panel ids,
   every panel inside 24 columns and overlapping no other, every panel and target on the `datasource` variable, every
   variable a known type. Each collector configuration's pipelines name only components it defines, and use each one;
   each `${env:…}` it reads is listed in its header.
4. **promtool**, when a verified copy is here (conformance/tools/fetch_tool.py fetches the pinned release by hand; this
   step never uses the network): `promtool check config`, `check rules` and `test rules` on each package's files.
   Without one the report says promtool was **not run**, never that it passed.
5. **The command.** `fortis metrics` writes the shop's files with `--out` (equal to the goldens, header apart), its
   `--check` of the golden folder finds nothing, and the v0.4 shop (no `operations`) is refused with E-TEL-013.

Exit status 1 when anything differs."""
from __future__ import annotations

import argparse
import copy
import hashlib
import json
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import Dict, List, Optional, Tuple

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(ROOT))
import fetch_tool  # noqa: E402
import hostcmd  # noqa: E402
from telemetry import definition as D  # noqa: E402
from telemetry import generate as G  # noqa: E402
from telemetry import querycheck as Q  # noqa: E402
from telemetry import yamlread as Y  # noqa: E402

FORTIS = ROOT / "bin" / "fortis"
KIT = ROOT / "tests" / "cases" / "telemetry" / "kit"
GRAFANA = ROOT / "conformance" / "telemetry" / "grafana"
WORK = ROOT / "build" / "monitoring"
TOOLCHAIN = "1.1.0"
PACKAGES = {"shop": "examples/showcase/v0.5.0-shop", "orders": "examples/showcase/v0.3.1-persistent-orders",
            "quotes": "examples/showcase/v0.7.0-quotes"}
COMMAND_SECONDS = 600


# ---- JSON Schema, draft-07: the keywords Grafana's schemas use --------------------------------------------------------

KNOWN = {"$schema", "$ref", "definitions", "description", "default", "type", "enum", "const", "properties", "required",
         "additionalProperties", "items", "allOf", "oneOf", "anyOf", "pattern", "minimum", "maximum", "exclusiveMinimum",
         "exclusiveMaximum", "minLength", "maxLength", "minItems", "maxItems", "format", "title", "examples"}


def _type_ok(value, kind: str) -> bool:
    if kind == "object":
        return isinstance(value, dict)
    if kind == "array":
        return isinstance(value, list)
    if kind == "string":
        return isinstance(value, str)
    if kind == "boolean":
        return isinstance(value, bool)
    if kind == "null":
        return value is None
    if kind == "integer":
        return not isinstance(value, bool) and (isinstance(value, int) or (isinstance(value, float) and value.is_integer()))
    if kind == "number":
        return not isinstance(value, bool) and isinstance(value, (int, float))
    raise ValueError(f"unknown type {kind}")


def schema_errors(value, schema, root, path: str = "") -> List[str]:
    """The errors of `value` against a draft-07 schema, with JSON Pointers; a keyword this evaluator does not know is
    itself an error, so a schema can never pass a document by using one (`format` and the annotations excepted)."""
    if schema is True or schema == {}:
        return []
    if schema is False:
        return [f"{path or '/'}: nothing is allowed here"]
    unknown = sorted(set(schema) - KNOWN)
    if unknown:
        return [f"{path or '/'}: the schema uses {', '.join(unknown)}, which this evaluator does not read"]
    if "$ref" in schema:
        ref = schema["$ref"]
        if not ref.startswith("#/definitions/"):
            return [f"{path or '/'}: the reference {ref} is not one this evaluator follows"]
        return schema_errors(value, root["definitions"][ref[len("#/definitions/"):]], root, path)
    out: List[str] = []
    where = path or "/"
    kind = schema.get("type")
    if kind is not None:
        kinds = kind if isinstance(kind, list) else [kind]
        if not any(_type_ok(value, k) for k in kinds):
            return [f"{where}: expected {' or '.join(kinds)}"]
    if "const" in schema and not _equal(value, schema["const"]):
        out.append(f"{where}: must be {json.dumps(schema['const'])}")
    if "enum" in schema and not any(_equal(value, e) for e in schema["enum"]):
        out.append(f"{where}: must be one of {json.dumps(schema['enum'])}")
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        if "minimum" in schema and value < schema["minimum"]:
            out.append(f"{where}: below {schema['minimum']}")
        if "maximum" in schema and value > schema["maximum"]:
            out.append(f"{where}: above {schema['maximum']}")
        if "exclusiveMinimum" in schema and value <= schema["exclusiveMinimum"]:
            out.append(f"{where}: not above {schema['exclusiveMinimum']}")
        if "exclusiveMaximum" in schema and value >= schema["exclusiveMaximum"]:
            out.append(f"{where}: not below {schema['exclusiveMaximum']}")
    if isinstance(value, str):
        if len(value) < schema.get("minLength", 0):
            out.append(f"{where}: shorter than {schema['minLength']}")
        if "maxLength" in schema and len(value) > schema["maxLength"]:
            out.append(f"{where}: longer than {schema['maxLength']}")
        if "pattern" in schema and re.search(schema["pattern"], value) is None:
            out.append(f"{where}: does not match {schema['pattern']}")
    if isinstance(value, dict):
        out += [f"{where}: {k} is required" for k in schema.get("required", []) if k not in value]
        props = schema.get("properties", {})
        for k, v in value.items():
            sub = f"{path}/{k}"
            if k in props:
                out += schema_errors(v, props[k], root, sub)
            elif "additionalProperties" in schema:
                extra = schema["additionalProperties"]
                if extra is False:
                    out.append(f"{sub}: not a property the schema allows")
                elif isinstance(extra, dict):
                    out += schema_errors(v, extra, root, sub)
    if isinstance(value, list):
        if len(value) < schema.get("minItems", 0):
            out.append(f"{where}: fewer than {schema['minItems']} items")
        if "maxItems" in schema and len(value) > schema["maxItems"]:
            out.append(f"{where}: more than {schema['maxItems']} items")
        if isinstance(schema.get("items"), dict):
            for i, v in enumerate(value):
                out += schema_errors(v, schema["items"], root, f"{path}/{i}")
    for sub in schema.get("allOf", []):
        out += schema_errors(value, sub, root, path)
    if "anyOf" in schema and all(schema_errors(value, s, root, path) for s in schema["anyOf"]):
        out.append(f"{where}: matches none of anyOf")
    if "oneOf" in schema:
        held = [s for s in schema["oneOf"] if not schema_errors(value, s, root, path)]
        if len(held) != 1:
            out.append(f"{where}: matches {len(held)} of oneOf, not exactly one")
    return out


def _equal(a, b) -> bool:
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def vendored() -> Tuple[dict, dict, List[str]]:
    """Grafana's two schemas, with a problem for each file whose SHA-256 is not the recorded one."""
    source = json.loads((GRAFANA / "source.json").read_text(encoding="utf-8"))
    problems = []
    for name, entry in source["files"].items():
        data = (GRAFANA / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != entry["sha256"]:
            problems.append(f"conformance/telemetry/grafana/{name}: its SHA-256 is not the one source.json records")
    dashboard = json.loads((GRAFANA / "dashboard.jsonschema.json").read_text(encoding="utf-8"))
    query = json.loads((GRAFANA / "prometheus.jsonschema.json").read_text(encoding="utf-8"))
    return dashboard, query, problems


# ---- structure ---------------------------------------------------------------------------------------------------

VARIABLE_TYPES = {"query", "adhoc", "groupby", "constant", "datasource", "interval", "textbox", "custom", "system"}


def dashboard_problems(doc: dict, dashboard_schema: dict, query_schema: dict) -> List[str]:
    out = schema_errors(doc, dashboard_schema, dashboard_schema)
    if doc.get("schemaVersion") != G.SCHEMA_VERSION:
        out.append(f"schemaVersion is {doc.get('schemaVersion')}, not {G.SCHEMA_VERSION}")
    if not G.HEADER_RE.fullmatch(str(doc.get("description", ""))):
        out.append("the description is not the generated header")
    variables = {v.get("name"): v for v in doc.get("templating", {}).get("list", [])}
    for name, v in variables.items():
        if v.get("type") not in VARIABLE_TYPES:
            out.append(f"variable {name}: the type {v.get('type')!r} is not one Grafana knows")
    if variables.get("datasource", {}).get("type") != "datasource":
        out.append("there is no datasource variable")
    ids, boxes = set(), []
    every = []
    for p in doc.get("panels", []):
        every.append(p)
        every += p.get("panels", [])
    for p in every:
        pid = p.get("id")
        if pid in ids:
            out.append(f"panel {pid}: the id is used twice")
        ids.add(pid)
        g = p.get("gridPos", {})
        x, y, w, h = g.get("x", 0), g.get("y", 0), g.get("w", 0), g.get("h", 0)
        if x < 0 or w <= 0 or x + w > 24 or h <= 0 or y < 0:
            out.append(f"panel {pid}: gridPos {g} is not inside 24 columns")
        for qid, (qx, qy, qw, qh) in boxes:
            if x < qx + qw and qx < x + w and y < qy + qh and qy < y + h:
                out.append(f"panel {pid} overlaps panel {qid}")
        boxes.append((pid, (x, y, w, h)))
        if p.get("type") == "row":
            continue
        if p.get("datasource") != G.DATASOURCE:
            out.append(f"panel {pid}: its datasource is not the datasource variable")
        for i, t in enumerate(p.get("targets", [])):
            out += [f"panel {pid} target {i}: {e}" for e in schema_errors(t, query_schema, query_schema)]
            if t.get("datasource") != G.DATASOURCE:
                out.append(f"panel {pid} target {i}: its datasource is not the datasource variable")
    return out


def collector_problems(text: str) -> List[str]:
    doc = Y.read(text).plain()
    out = []
    service = doc.get("service", {}).get("pipelines", {})
    used = {"receivers": set(), "processors": set(), "exporters": set()}
    for name, pipe in service.items():
        if name.split("/")[0] not in ("traces", "metrics", "logs"):
            out.append(f"pipeline {name}: not a signal the collector carries")
        for part in used:
            for component in pipe.get(part, []):
                used[part].add(component)
                if component not in (doc.get(part) or {}):
                    out.append(f"pipeline {name}: {part[:-1]} {component} is not defined")
    for part, names in used.items():
        for component in doc.get(part) or {}:
            if component not in names:
                out.append(f"{part[:-1]} {component} is defined and no pipeline uses it")
    head = "\n".join(line for line in text.split("\n") if line.startswith("#"))
    for var in sorted(set(re.findall(r"\$\{env:([A-Z0-9_]+)\}", text))):
        if var not in head:
            out.append(f"${{env:{var}}} is read and the header does not list it")
    return out


# ---- the steps -----------------------------------------------------------------------------------------------------

def golden(name: str, definition: dict, write: bool) -> List[str]:
    first = G.files(definition)
    again = G.files(copy.deepcopy(definition))
    out = [] if first == again else [f"{name}: two runs of the generators differ"]
    folder = KIT / name
    if write:
        if folder.exists():
            shutil.rmtree(folder)
        folder.mkdir(parents=True)
        for file, text in first:
            (folder / file).write_text(text, encoding="utf-8", newline="")
        return out
    have = sorted(p.name for p in folder.iterdir()) if folder.is_dir() else []
    if have != sorted(f for f, _ in first):
        out.append(f"{name}: the golden folder holds {have}, the generator writes {sorted(f for f, _ in first)}")
    for file, text in first:
        path = folder / file
        if path.exists() and path.read_text(encoding="utf-8") != text:
            out.append(f"{name}: {file} differs from tests/cases/telemetry/kit/{name}/{file} (run monitoring_check.py --write after a deliberate change)")
    return out


def mutations(name: str, definition: dict) -> List[Tuple[str, str, Optional[str]]]:
    """(case, file, the code its one record must have) for copies of the golden files with one change each."""
    s = G.stem(definition)
    return [("clean", "", None),
            ("metric", f"{s}.dashboard.json", "E-TEL-008"),
            ("bare-histogram", f"{s}.dashboard.json", "E-TEL-008"),
            ("label", f"{s}.rules.yml", "E-TEL-009"),
            ("route", f"{s}.rules.test.yml", "E-TEL-010"),
            ("regex", f"{s}.dashboard.json", "E-TEL-010"),
            ("unreadable", f"{s}.rules.yml", "E-TEL-011"),
            ("edited", f"{s}.rules.yml", "E-TEL-012"),
            ("stale-dashboard", f"{s}.dashboard.json", "E-TEL-012")]


def mutate(case: str, text: str, definition: dict) -> str:
    """One change to a golden file; a change to a query is made in a copy without the generated header, as a person
    editing a copy would."""
    def copy_of(t: str) -> str:
        if t.startswith("# Generated"):
            return t.split("\n", 1)[1]
        doc = json.loads(t)
        doc["description"] = "A copy of the generated dashboard."
        return json.dumps(doc, indent=2) + "\n"
    if case == "metric":
        return copy_of(text).replace("rate(http_requests_total{", "rate(http_request_total{", 1)
    if case == "bare-histogram":
        return copy_of(text).replace("http_request_duration_seconds_bucket{", "http_request_duration_seconds{", 1)
    if case == "label":
        return copy_of(text).replace("sum by (route)", "sum by (path)", 1)
    if case == "route":
        route = G.ordinary_routes(definition)[0]["route"]
        return copy_of(text).replace(f'route=\\"{route}\\"', 'route=\\"/no/such/route\\"', 1).replace(f'route="{route}"', 'route="/no/such/route"', 1)
    if case == "regex":
        return copy_of(text).replace('status=~\\"5..\\"', 'status=~\\"6..\\"', 1)
    if case == "unreadable":
        return copy_of(text).replace("== 0", "== = 0", 1)
    if case == "edited":
        return text.replace(f"> {G.ERROR_SHARE}", "> 0.5", 1)
    if case == "stale-dashboard":
        doc = json.loads(text)
        doc["panels"] = doc["panels"][:-1]
        return json.dumps(doc, indent=2) + "\n"
    return text


def self_check(name: str, definition: dict) -> List[str]:
    out = []
    for case, file, code in mutations(name, definition):
        folder = WORK / "mutations" / name / case
        if folder.exists():
            shutil.rmtree(folder)
        shutil.copytree(KIT / name, folder)
        if file:
            path = folder / file
            before = path.read_text(encoding="utf-8")
            after = mutate(case, before, definition)
            if after == before:
                out.append(f"{name} {case}: the mutation changed nothing in {file}")
                continue
            path.write_text(after, encoding="utf-8", newline="")
        records, _ = Q.check(definition, [str(folder)])
        codes = [r["code"] for r in records]
        if codes != ([code] if code else []):
            out.append(f"{name} {case}: the query check gave {codes or 'no record'}, not {code or 'no record'}"
                       + "".join(f"\n    {r['file']}: {r['code']} {r['message']}" for r in records))
            continue
        for r in records:
            from diagnostics import validate
            errors = validate(r)
            if errors:
                out.append(f"{name} {case}: the record is not a valid diagnostic record: {errors}")
    return out


def structure(name: str, definition: dict, schemas) -> List[str]:
    dashboard_schema, query_schema = schemas
    s = G.stem(definition)
    out = [f"{name} dashboard: {p}" for p in dashboard_problems(json.loads(G.dashboard(definition)), dashboard_schema, query_schema)]
    out += [f"{name} collector.yml: {p}" for p in collector_problems(G.collector(definition))]
    config = Y.read(G.prometheus_config(definition)).plain()
    if config.get("rule_files") != [f"{s}.rules.yml"]:
        out.append(f"{name} prometheus.yml: rule_files is {config.get('rule_files')}, not the rules file")
    jobs = [c.get("job_name") for c in config.get("scrape_configs", [])]
    if jobs != [G.job(definition)]:
        out.append(f"{name} prometheus.yml: the scrape jobs are {jobs}, not the dashboard's job {G.job(definition)}")
    return out


def promtool(names: List[str]) -> Tuple[str, List[str]]:
    path, why = fetch_tool.verified("promtool")
    if path is None:
        return f"not run: {why}", []
    out = []
    for name in names:
        folder = KIT / name
        stem = next(p.name[:-len(".rules.yml")] for p in folder.iterdir() if p.name.endswith(".rules.yml") and ".test." not in p.name)
        for args in (["check", "config", "prometheus.yml"], ["check", "rules", f"{stem}.rules.yml"], ["test", "rules", f"{stem}.rules.test.yml"]):
            r = subprocess.run([path, *args], cwd=str(folder), capture_output=True, text=True, encoding="utf-8", timeout=120)
            if r.returncode != 0:
                out.append(f"{name}: promtool {' '.join(args)}: exit {r.returncode}\n" + (r.stdout + r.stderr).strip())
    return f"run: promtool {pinned_version()} on {', '.join(names)}", out


def pinned_version() -> str:
    return fetch_tool.pins()["promtool"]["version"]


def fortis(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run([*hostcmd.command(FORTIS), "metrics", *args], cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8",
                          timeout=COMMAND_SECONDS)


def command() -> List[str]:
    out = []
    folder = WORK / "command"
    if folder.exists():
        shutil.rmtree(folder)
    r = fortis(PACKAGES["shop"], "--out", str(folder.relative_to(ROOT)))
    if r.returncode != 0:
        return [f"fortis metrics {PACKAGES['shop']} --out: exit {r.returncode}\n{r.stdout}{r.stderr}"]
    for p in sorted((KIT / "shop").iterdir()):
        written = folder / p.name
        if not written.exists() or not G.same(written.read_text(encoding="utf-8"), p.read_text(encoding="utf-8")):
            out.append(f"fortis metrics --out wrote {p.name} differently from its golden, header apart")
    r = fortis(PACKAGES["shop"], "--check", str((KIT / "shop").relative_to(ROOT)), "--format", "json")
    if r.returncode != 0 or r.stdout.strip():
        out.append(f"fortis metrics --check of the shop's goldens: exit {r.returncode}\n{r.stdout}{r.stderr}")
    r = fortis("examples/showcase/v0.4.0-shop", "--grafana", "--format", "json")
    records = [json.loads(line) for line in r.stdout.splitlines() if line.strip()]
    if r.returncode != 1 or [x["code"] for x in records] != ["E-TEL-013"]:
        out.append(f"fortis metrics examples/showcase/v0.4.0-shop --grafana: exit {r.returncode}, not one E-TEL-013\n{r.stdout}{r.stderr}")
    return out


def main(argv: List[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--json", action="store_true", help="the report as one JSON object on standard output, after the lines")
    ap.add_argument("--report", metavar="FILE", help="the report as JSON, written to FILE")
    ap.add_argument("--write", action="store_true", help="write the golden files instead of comparing them")
    ap.add_argument("--no-command", action="store_true", help="leave out step 5, which checks three packages through the command")
    args = ap.parse_args(argv)
    started = time.monotonic()
    WORK.mkdir(parents=True, exist_ok=True)
    dashboard_schema, query_schema, problems = vendored()
    sections: Dict[str, List[str]] = {"vendored": problems}
    definitions = {name: D.derive(str(ROOT / path), TOOLCHAIN) for name, path in PACKAGES.items()}
    sections["golden"] = [p for n, d in definitions.items() for p in golden(n, d, args.write)]
    sections["self-check"] = [p for n, d in definitions.items() for p in self_check(n, d)]
    sections["structure"] = [p for n, d in definitions.items() for p in structure(n, d, (dashboard_schema, query_schema))]
    promtool_status, sections["promtool"] = promtool(list(PACKAGES))
    sections["command"] = [] if args.no_command else command()
    total = sum(len(v) for v in sections.values())
    for section, items in sections.items():
        print(f"{section}: {'PASS' if not items else 'FAIL'}" + (f" ({promtool_status})" if section == "promtool" else ""))
        for p in items:
            print("  " + p.replace("\n", "\n  "))
    report = {"step": "monitoring", "packages": list(PACKAGES), "promtool": promtool_status,
              "sections": {k: v for k, v in sections.items()}, "problems": total, "seconds": round(time.monotonic() - started, 1)}
    if args.report:
        Path(args.report).write_text(json.dumps(report, indent=1) + "\n", encoding="utf-8", newline="")
    if args.json:
        print(json.dumps(report))
    print(f"monitoring: {'PASS' if not total else 'FAIL'}: {len(PACKAGES)} packages; promtool {promtool_status}; {total} problems")
    return 1 if total else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
