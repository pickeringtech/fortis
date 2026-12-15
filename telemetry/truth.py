"""Whether a telemetry definition is true of what a service emitted (Platform 6.8; PLAT-06-13; X-1412).

`compare(definition, observed, reached)` holds the definition to one run of a service, both ways:

- **emitted within defined**: every scraped family is in the definition with its type and help; every series has its
  family's label names (and `le` on a bucket) and values in their domains (`definition.unlisted`, the live view's
  drift function); every span matches an entry by kind and name, its attributes among the entry's with their types
  and values, its resource the definition's; every record's kind is listed with its fields, a `log` record matches a
  listed statement, an observation record a listed schema;
- **defined within emitted**: every family marked `always` is scraped, every route template is counted in
  `http_requests_total`, and every family, span, record kind and log statement the exercise says it `reached` is seen.

`observed` is `{"metrics": exposition text or None, "spans": [OTLP span], "resources": [[OTLP attribute]], "records":
[record], "service_name": the name the service was given}`; `reached` is `{"families", "spans": [[kind, name]],
"records", "statements": [[function, message]]}`. Each problem is one line naming the signal, the item and the value.
conformance/tools/telemetry_definition_check.py runs it on the example services on every backend;
tests/cases/telemetry/truth.json holds its rows, the mutations that must each fail among them."""
from __future__ import annotations

import re
from typing import Dict, List, Optional

from telemetry import definition as D
from telemetry import exposition as X

KINDS = {1: "INTERNAL", 2: "SERVER", 3: "CLIENT", 4: "PRODUCER", 5: "CONSUMER"}


def _value(v: dict):
    """An OTLP attribute value: a string, or an int from its decimal text."""
    if "stringValue" in v:
        return v["stringValue"]
    if "intValue" in v:
        return int(v["intValue"])
    return next(iter(v.values()), None)


def _type_of(v: dict) -> str:
    return "int" if "intValue" in v else "string" if "stringValue" in v else "other"


def _in_domain(entry: dict, value) -> bool:
    if "values" in entry:
        return value in entry["values"]
    o = entry.get("open", {})
    if "pattern" in o:
        return re.fullmatch(o["pattern"], str(value)) is not None or value == o.get("overflow")
    return True


def span_name(template: str, attributes: Dict[str, object]) -> Optional[str]:
    """The name a template gives over a span's attributes: each `{key}` its value; a placeholder whose attribute is
    absent left out with the space before it."""
    out = template
    for key in re.findall(r"\{([^{}]+)\}", template):
        if key in attributes:
            out = out.replace("{" + key + "}", str(attributes[key]))
        else:
            out = out.replace(" {" + key + "}", "").replace("{" + key + "}", "")
    return out


def _metrics(definition: dict, text: Optional[str], problems: List[str], reached: dict) -> None:
    served = definition["endpoints"]["metrics"] is not None
    if text is None:
        if served:
            problems.append("metrics: /metrics was not scraped, and the definition says it is served")
        return
    if not served:
        problems.append("metrics: /metrics answered, and the definition says it is not served")
        return
    try:
        e = X.read(text)
        for fam in e.families:
            if fam.type == "histogram":
                X.histograms(fam)
    except X.ExpositionError as error:
        problems.append(f"metrics: the exposition does not read: {error}")
        return
    families = {f["name"]: f for f in definition["metrics"]}
    for fam in e.families:
        f = families.get(fam.name)
        if f is None:
            problems.append(f"metrics: the family {fam.name} is not in the definition")
            continue
        if fam.type != f["type"]:
            problems.append(f"metrics: {fam.name} is a {fam.type}, and the definition says {f['type']}")
        if fam.help != f["help"]:
            problems.append(f"metrics: {fam.name}'s help is {fam.help!r}, and the definition says {f['help']!r}")
    listed = set(families)
    for key in D.unlisted(definition, e):
        name = key.split("{")[0]
        if any(name == fam or name in (fam + "_bucket", fam + "_sum", fam + "_count") for fam in listed):
            problems.append(f"metrics: the series {key} is not in the definition")
    for name in D.missing(definition, e):
        problems.append(f"metrics: the family {name} is always served, and the scrape does not have it")
    requests = e.family("http_requests_total")
    if requests is not None and "http_requests_total" in families:
        seen = {s.label("route") for s in requests.samples}
        route = next((lab for lab in families["http_requests_total"]["labels"] if lab["name"] == "route"), None)
        for value in (route or {}).get("values", []):
            if value not in seen and value not in reached.get("unreached_routes", []):
                problems.append(f"metrics: the route {value} is in the definition, and http_requests_total never counts it")
    for name in reached.get("families", []):
        if e.family(name) is None:
            problems.append(f"metrics: the exercise reaches the family {name}, and the scrape does not have it")


def _spans(definition: dict, spans: List[dict], resources: List[list], service_name: Optional[str], problems: List[str], reached: dict) -> None:
    traces = definition["traces"]
    if traces is None:
        if spans:
            problems.append(f"traces: {len(spans)} spans exported, and the definition says the program exports none")
        return
    entries = traces["spans"]
    matched = set()
    for sp in spans:
        kind = KINDS.get(sp.get("kind"), str(sp.get("kind")))
        attrs = {a["key"]: a["value"] for a in sp.get("attributes", [])}
        values = {k: _value(v) for k, v in attrs.items()}
        entry = next((en for en in entries if en["kind"] == kind and span_name(en["name"], values) == sp.get("name")), None)
        if entry is None:
            problems.append(f"traces: the span {kind} {sp.get('name')!r} is not in the definition")
            continue
        matched.add((entry["kind"], entry["name"]))
        known = {a["key"]: a for a in entry["attributes"]}
        for key, v in attrs.items():
            a = known.get(key)
            if a is None:
                problems.append(f"traces: the span {kind} {sp.get('name')!r} has the attribute {key}, which its entry does not list")
            elif _type_of(v) != a["type"]:
                problems.append(f"traces: {key} of {kind} {sp.get('name')!r} is {_type_of(v)}, and the definition says {a['type']}")
            elif not _in_domain(a, values[key]):
                problems.append(f"traces: {key} of {kind} {sp.get('name')!r} is {values[key]!r}, outside the definition's values")
    for kind, name in reached.get("spans", []):
        if (kind, name) not in matched:
            problems.append(f"traces: the exercise reaches the span {kind} {name!r}, and no exported span matches it")
    listed = {r["key"]: r for r in traces["resource"]}
    for attributes in resources:
        given = {a["key"]: _value(a["value"]) for a in attributes}
        for key, value in given.items():
            r = listed.get(key)
            if r is None:
                problems.append(f"traces: the resource has {key}, which the definition does not list")
            elif "value" in r and value != r["value"]:
                problems.append(f"traces: the resource's {key} is {value!r}, and the definition says {r['value']!r}")
            elif "default" in r and value not in (r["default"], service_name):
                problems.append(f"traces: the resource's {key} is {value!r}, neither {r['default']!r} nor what {r['setting']} gave")
            elif "open" in r and not _in_domain(r, value):
                problems.append(f"traces: the resource's {key} is {value!r}, outside the definition's pattern")
        for key in listed:
            if key not in given:
                problems.append(f"traces: the resource has no {key}, which the definition lists")


def route_values(definition: dict) -> List[str]:
    """The route templates a request is counted, traced and recorded under: `http_requests_total`'s `route` values,
    else the SERVER span's `http.route` values."""
    for f in definition.get("metrics", []):
        if f["name"] == "http_requests_total":
            return next((lab.get("values", []) for lab in f["labels"] if lab["name"] == "route"), [])
    for entry in (definition["traces"] or {}).get("spans", []):
        if entry["kind"] == "SERVER":
            return next((a.get("values", []) for a in entry["attributes"] if a["key"] == "http.route"), [])
    return []


def _message(template: str, message: str) -> bool:
    return re.fullmatch(".*".join(re.escape(part) for part in template.split("{}")), message, re.S) is not None


def _records(definition: dict, records: List[dict], problems: List[str], reached: dict) -> None:
    kinds = {r["kind"]: r for r in definition["records"]}
    seen_kinds, seen_statements = set(), set()
    for rec in records:
        kind = rec.get("kind")
        r = kinds.get(kind)
        if r is None:
            problems.append(f"records: the kind {kind} is not in the definition")
            continue
        seen_kinds.add(kind)
        fields = [f.rstrip("?") for f in r["fields"]]
        for key in rec:
            if key not in fields:
                problems.append(f"records: a {kind} record has the field {key}, which the definition does not list")
        for f in r["fields"]:
            if not f.endswith("?") and f not in rec:
                problems.append(f"records: a {kind} record has no {f}, which the definition says it always has")
        if kind == "log":
            names = sorted((rec.get("fields") or {}).keys())
            st = next((s for s in r.get("statements", []) if s["function"] == rec.get("function") and s["level"] == rec.get("level")
                       and sorted(s["fields"]) == names and _message(s["message"], rec.get("message", ""))), None)
            if st is None:
                problems.append(f"records: the log record {rec.get('level')} {rec.get('message')!r} in {rec.get('function')} matches no listed statement")
            else:
                seen_statements.add((st["function"], st["message"]))
        elif kind in ("observation-frame", "observation-event"):
            # a record names its schema without its version; the definition gives the identity, `Name.vN`
            schemas = {o["schema"].rsplit(".v", 1)[0]: o for o in r.get("observations", [])}
            o = schemas.get(rec.get("schema"))
            if o is None:
                problems.append(f"records: the {kind} record's schema {rec.get('schema')} is not listed")
            elif kind == "observation-frame" and rec.get("function") not in {f.split(".")[-1] for f in o["functions"]}:
                problems.append(f"records: the {kind} record's function {rec.get('function')} is not listed for {o['schema']}")
        elif kind == "runtime-failure" and "codes" in r and rec.get("code") not in r["codes"]:
            problems.append(f"records: the runtime-failure record's code {rec.get('code')} is not listed")
        elif kind == "access" and definition["service"] is not None:
            if rec.get("route") not in route_values(definition):
                problems.append(f"records: the access record's route {rec.get('route')!r} is not a listed route")
    for kind in reached.get("records", []):
        if kind not in seen_kinds:
            problems.append(f"records: the exercise reaches the kind {kind}, and no record of it was written")
    for function, message in reached.get("statements", []):
        if (function, message) not in seen_statements:
            problems.append(f"records: the exercise reaches the statement {message!r} in {function}, and no record matches it")


def compare(definition: dict, observed: dict, reached: dict) -> List[str]:
    problems: List[str] = []
    _metrics(definition, observed.get("metrics"), problems, reached)
    _spans(definition, observed.get("spans", []), observed.get("resources", []), observed.get("service_name"), problems, reached)
    _records(definition, observed.get("records", []), problems, reached)
    return problems
