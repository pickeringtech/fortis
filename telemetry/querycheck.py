"""The query check (Platform 6.8; PLAT-06-14, PLAT-06-15; X-1412): `fortis metrics [DIR] --check PATH...`.

It reads Grafana dashboards (every panel's targets, nested rows' panels included, every query variable's query and
every annotation's query), Prometheus rules files (`groups[].rules[].expr`), Prometheus configurations (it follows
their `rule_files`), `promtool test rules` files (their input series and expressions) and OpenTelemetry Collector
configurations, written by anyone, and refuses every query that names a metric, a label or a closed label's value
the program's telemetry definition does not have:

- E-TEL-008: a metric the definition does not have, or a histogram's bare name (it selects nothing in Prometheus);
- E-TEL-009: a label that none of the families the query reads at that point has;
- E-TEL-010: a value outside a closed label's values, a regular expression that matches none of them, a custom
  variable's option outside them, or a value an open label's pattern refuses;
- E-TEL-011: a query this reader cannot read (telemetry/promql.py), or a file that is none of those kinds;
- E-TEL-012: a file with the generated header that the generator would now write differently;
- E-TEL-013 (raised by the caller): a program that serves no /metrics.

Prometheus's own `up` and `scrape_*` series, `ALERTS` and `ALERTS_FOR_STATE`, the names that recording rules in the
checked files define, and names `--foreign REGEX` admits are allowed. `job` and `instance` are target labels: any
query may name them with any value. `!=` and `!~` exclude, so their values are not checked. A target on a datasource
that is not Prometheus (Loki, Tempo, an expression) is not read; the summary counts it. The check judges names and
values, not meaning."""
from __future__ import annotations

import difflib
import glob
import json
import os
import re
from dataclasses import dataclass, field
from typing import Dict, List, Optional, Set, Tuple

from telemetry import generate as G
from telemetry import jsonpos, promql as P, yamlread as Y

RULE_QUERY = "PLAT-06-14"
RULE_KIT = "PLAT-06-15"
TARGET_LABELS = ("job", "instance")
ANY = None                                   # a scope whose labels this check cannot know: nothing in it is judged
SCRAPE = re.compile(r"scrape_[a-z_]+")


@dataclass
class Finding:
    code: str
    message: str
    file: str
    line: int
    column: int
    fields: Dict[str, object]

    def record(self) -> dict:
        rule = RULE_KIT if self.code in ("E-TEL-012", "E-TEL-013") else RULE_QUERY
        return {"class": "Telemetry", "code": self.code, "column": self.column, "fields": self.fields, "file": self.file,
                "line": self.line, "message": self.message, "rule": rule, "severity": "error", "status": "violated"}


@dataclass
class Query:
    """A query to read: its text, where it stands, and what names it."""
    text: str
    file: str
    line: int
    column: int
    location: str
    projection: str
    variables: Dict[str, dict] = field(default_factory=dict)   # a dashboard's variables by name
    variable_query: bool = False
    series: bool = False                                       # a promtool input series: `metric{labels}` alone


@dataclass
class Summary:
    files: int = 0
    queries: int = 0
    not_checked: int = 0


class Check:
    def __init__(self, definition: dict, foreign: Optional[str] = None):
        self.d = definition
        self.package = definition["package"]["name"]
        self.families = {f["name"]: f for f in definition["metrics"]}
        self.series = {}                     # every series name a query may select -> (family, suffix)
        for f in definition["metrics"]:
            if f["type"] == "histogram":
                for s in f.get("series", ["_bucket", "_sum", "_count"]):
                    self.series[f["name"] + s] = (f, s)
            else:
                self.series[f["name"]] = (f, "")
        self.foreign = re.compile(foreign) if foreign else None
        self.recorded: Dict[str, Optional[Set[str]]] = {}
        self.findings: List[Finding] = []
        self.summary = Summary()

    # -- findings -------------------------------------------------------------------------------------------------

    def find(self, q: Query, code: str, message: str, at: int, **named) -> None:
        fields = {"plan_line": q.line, "projection": q.projection, "field": str(next(iter(named.values()), "")) if named else "",
                  "location": q.location, "query": q.text, "offset": at}
        fields.update(named)
        self.findings.append(Finding(code, message, q.file, q.line, q.column, fields))

    # -- one query ------------------------------------------------------------------------------------------------

    def query(self, q: Query) -> None:
        self.summary.queries += 1
        try:
            if q.variable_query:
                vq = P.variable_query(q.text)
            elif q.series:
                expr = P.parse(q.text)
                if not isinstance(expr, P.Selector) or expr.range is not None:
                    raise P.PromQLError("an input series is a metric with its labels, `metric{label=\"value\"}`", 0)
            else:
                expr = P.parse(q.text)
        except P.PromQLError as e:
            self.find(q, "E-TEL-011", f"the query cannot be read: {e.message}", e.offset)
            return
        if q.variable_query:
            if vq.kind == "query_result" and vq.expr is not None:
                self.labels_of(vq.expr, q)
            elif vq.selector is not None:
                scope = self.labels_of(vq.selector, q)
                if vq.label and scope is not ANY and vq.label[0] not in scope:
                    self.missing_label(q, vq.label[0], vq.label[1], vq.selector, scope)
            elif vq.kind == "label_values" and vq.label:
                every = set(TARGET_LABELS) | {lab["name"] for f in self.d["metrics"] for lab in f["labels"]}
                if any(f["type"] == "histogram" for f in self.d["metrics"]):
                    every.add("le")
                if vq.label[0] not in every:
                    self.find(q, "E-TEL-009", f"no metric of {self.package} has the label `{vq.label[0]}`", vq.label[1],
                              label=vq.label[0], candidates=sorted(every))
            return
        self.labels_of(expr, q)

    # -- the labels each part of a query can carry ----------------------------------------------------------------

    def labels_of(self, e, q: Query, in_quantile: bool = False):
        """The labels the series of `e` can carry (ANY when unknown), checking every name and value on the way."""
        if isinstance(e, P.Selector):
            return self.selector(e, q, in_quantile)
        if isinstance(e, (P.Number, P.String, P.Variable)):
            return set()
        if isinstance(e, (P.Paren, P.Unary, P.Subquery)):
            return self.labels_of(e.expr, q, in_quantile)
        if isinstance(e, P.Call):
            return self.call(e, q, in_quantile)
        if isinstance(e, P.Aggregate):
            if e.param is not None:
                self.labels_of(e.param, q)
            inner = self.labels_of(e.expr, q, in_quantile)
            made = set()
            if e.op == "count_values" and isinstance(e.param, P.String):
                made.add(e.param.value)
            for name, at in e.grouping or []:
                if not name.startswith("$") and inner is not ANY and name not in inner:
                    self.missing_label(q, name, at, e.expr, inner)
            if e.op in ("topk", "bottomk", "limitk", "limit_ratio"):
                return inner
            if e.grouping is None:
                return made
            names = {n for n, _ in e.grouping}
            if any(n.startswith("$") for n in names):
                return ANY
            if e.without:
                return ANY if inner is ANY else (inner - names) | made
            return names | made
        if isinstance(e, P.Binary):
            lhs = self.labels_of(e.lhs, q, in_quantile)
            rhs = self.labels_of(e.rhs, q, in_quantile)
            both = ANY if lhs is ANY or rhs is ANY else lhs | rhs
            for name, at in (e.matching or []) + (e.group or []):
                if not name.startswith("$") and both is not ANY and name not in both:
                    self.missing_label(q, name, at, None, both)
            if both is ANY:
                return ANY
            if e.matching is not None and not e.ignoring and not e.group_side and e.op not in P.SET_OPS:
                return {n for n, _ in e.matching}
            return both
        return ANY

    def call(self, e: P.Call, q: Query, in_quantile: bool = False):
        args = e.args
        if e.func == "histogram_quantile" and len(args) == 2:
            self.labels_of(args[0], q)
            inner = self.labels_of(args[1], q, in_quantile=True)
            return ANY if inner is ANY else inner - {"le"}
        scopes = [self.labels_of(a, q, in_quantile) for a in args]
        vectors = [s for a, s in zip(args, scopes) if not isinstance(a, (P.Number, P.String, P.Variable))]
        inner = vectors[0] if vectors else set()
        if e.func in P.LABEL_FREE:
            return set()
        if e.func in ("label_replace", "label_join") and len(args) >= 3 and all(isinstance(a, P.String) for a in args[1:]):
            sources = [args[3]] if e.func == "label_replace" and len(args) > 3 else args[3:]
            for src in sources:
                if src.value and inner is not ANY and src.value not in inner:
                    self.missing_label(q, src.value, src.offset, args[0], inner)
            return ANY if inner is ANY else inner | {args[1].value}
        if e.func in ("sort_by_label", "sort_by_label_desc"):
            for a in args[1:]:
                if isinstance(a, P.String) and inner is not ANY and a.value not in inner:
                    self.missing_label(q, a.value, a.offset, args[0], inner)
        if e.func == "info":
            return ANY
        return inner

    def family_of(self, s: P.Selector) -> Optional[str]:
        """The metric name a selector gives, by name or by an `__name__` equality; None when it gives none."""
        name = s.name
        if name is None:
            eq = [m for m in s.matchers if m.label == "__name__" and m.op == "="]
            if eq:
                name = eq[0].value
        return name

    def selector(self, s: P.Selector, q: Query, in_quantile: bool):
        name = self.family_of(s)
        regex = [m for m in s.matchers if m.label == "__name__" and m.op == "=~"]
        if name is None and regex:
            if P.variables(regex[0].value):
                return ANY
            try:
                pattern = re.compile(regex[0].value)
            except re.error:
                self.find(q, "E-TEL-011", f"`{regex[0].value}` is not a regular expression this check can read", regex[0].value_offset)
                return ANY
            picked = [v for k, v in sorted(self.series.items()) if pattern.fullmatch(k)]
            if not picked:
                self.find(q, "E-TEL-008", f"no metric of {self.package} matches `{regex[0].value}`", regex[0].value_offset,
                          metric=regex[0].value, candidates=sorted(self.series))
                return ANY
            return self.matchers(s, q, picked)
        if name is None:
            return ANY
        at = s.offset
        if P.variables(name):
            return ANY
        if name in self.recorded:
            labels = self.recorded[name]
            return ANY if labels is ANY else self.check_names_only(s, q, labels | set(TARGET_LABELS), name)
        if name == "up" or SCRAPE.fullmatch(name):
            return self.check_names_only(s, q, set(TARGET_LABELS), name)
        if name in ("ALERTS", "ALERTS_FOR_STATE") or (self.foreign and self.foreign.fullmatch(name)):
            return ANY
        if name in self.series:
            return self.matchers(s, q, [self.series[name]])
        f = self.families.get(name)
        if f is not None and f["type"] == "histogram":
            wanted = [name + "_bucket"] if in_quantile else [name + x for x in f.get("series", ["_bucket", "_sum", "_count"])]
            self.find(q, "E-TEL-008", f"`{name}` is a histogram: read it through _bucket, _sum or _count", at, metric=name, candidates=wanted)
            return ANY
        near = sorted(difflib.get_close_matches(name, list(self.series) + list(self.recorded), n=3, cutoff=0.6))
        self.find(q, "E-TEL-008", f"`{name}` is not a metric of {self.package}", at, metric=name, candidates=near or sorted(self.series))
        return ANY

    def check_names_only(self, s: P.Selector, q: Query, labels: Set[str], name: str):
        for m in s.matchers:
            if m.label != "__name__" and m.label not in labels:
                self.find(q, "E-TEL-009", f"`{name}` has no label `{m.label}`", m.offset, label=m.label,
                          candidates=sorted(labels - set(TARGET_LABELS)) or sorted(labels))
        return labels

    def matchers(self, s: P.Selector, q: Query, picked: List[tuple]):
        labels = set(TARGET_LABELS)
        specs: Dict[str, List[Tuple[dict, dict]]] = {}
        for f, suffix in picked:
            for lab in f["labels"]:
                labels.add(lab["name"])
                specs.setdefault(lab["name"], []).append((f, lab))
            if suffix == "_bucket":
                labels.add("le")
                specs.setdefault("le", []).append((f, {"name": "le", "values": f.get("buckets", []), "exact": True}))
        names = sorted({f["name"] + sfx for f, sfx in picked})
        for m in s.matchers:
            if m.label == "__name__":
                continue
            if m.label not in labels:
                own = sorted(labels - set(TARGET_LABELS))
                self.find(q, "E-TEL-009", f"`{names[0]}` has no label `{m.label}`" if len(names) == 1 else
                          f"none of {', '.join(f'`{n}`' for n in names)} has the label `{m.label}`", m.offset,
                          label=m.label, candidates=own)
                continue
            if m.label in TARGET_LABELS or m.op in ("!=", "!~"):
                continue
            self.value(q, m, specs[m.label], names)
        return labels

    # -- values ---------------------------------------------------------------------------------------------------

    def value(self, q: Query, m: P.Matcher, specs: List[Tuple[dict, dict]], names: List[str]) -> None:
        found = P.variables(m.value)
        if found:
            if len(found) != 1:
                return
            var_name, start, end = found[0]
            options = self.options(q, var_name)
            if options is None:
                return
            for o in options:
                text = m.value[:start] + (re.escape(o) if m.op == "=~" else o) + m.value[end:]
                problem = self.judge(m.op, text, specs)
                if problem:
                    self.find(q, "E-TEL-010", f"the variable `${var_name}` offers \"{o}\", which `{m.label}` never is", m.value_offset,
                              value=o, label=m.label, variable=var_name, candidates=problem)
                    return
            return
        problem = self.judge(m.op, m.value, specs)
        if problem is None:
            return
        if problem == "unreadable":
            self.find(q, "E-TEL-011", f"`{m.value}` is not a regular expression this check can read", m.value_offset, value=m.value)
            return
        if m.op == "=~":
            message = f"no value of `{m.label}` matches \"{m.value}\""
        elif m.label == "route":
            message = f"`route` is never \"{m.value}\": a route label is a template"
        elif m.label == "status" and names and names[0].startswith("http_request"):
            message = f"{self.package} never answers status \"{m.value}\""
        else:
            message = f"`{m.label}` is never \"{m.value}\""
        self.find(q, "E-TEL-010", message, m.value_offset, value=m.value, label=m.label, candidates=problem)

    def judge(self, op: str, value: str, specs: List[Tuple[dict, dict]]):
        """None when some family's label can take the value (or, for `=~`, a value the expression matches); else the
        candidates; "unreadable" for a regular expression Python's engine cannot read."""
        closed = []
        for _, lab in specs:
            if "values" in lab:
                closed += [v for v in lab["values"] if v not in closed]
                if op == "=" and value in lab["values"]:
                    return None
                if op == "=~":
                    try:
                        pattern = re.compile(value)
                    except re.error:
                        return "unreadable"
                    if any(pattern.fullmatch(v) for v in lab["values"]):
                        return None
            else:
                o = lab.get("open", {})
                if op == "=~" or "pattern" not in o or re.fullmatch(o["pattern"], value) or value == o.get("overflow") \
                        or value in o.get("known", []):
                    return None
                return [f"any value matching {o['pattern']}"] + list(o.get("known", []))
        if len(closed) <= 10 or op == "=~":
            return closed
        near = difflib.get_close_matches(value, closed, n=len(closed), cutoff=0.6)
        return sorted(near, key=closed.index) if near else closed

    def options(self, q: Query, name: str) -> Optional[List[str]]:
        """A dashboard variable's options when it lists them (custom, constant, textbox); None when the value is
        Grafana's or a target label's, or the variable's own query is checked instead."""
        v = q.variables.get(name)
        if v is None or v.get("type") not in ("custom", "constant", "textbox"):
            return None
        if v.get("options"):
            out = []
            for o in v["options"]:
                value = o.get("value") if isinstance(o, dict) else o
                for x in (value if isinstance(value, list) else [value]):
                    if isinstance(x, str) and x != "$__all" and x not in out:
                        out.append(x)
            return out
        query = v.get("query")
        if isinstance(query, str):
            if v.get("type") != "custom":
                return [query]
            out = []
            for part in re.split(r"(?<!\\),", query):
                part = part.strip()
                if " : " in part:
                    part = part.split(" : ", 1)[1]
                if part and part not in out:
                    out.append(part.replace("\\,", ","))
            return out
        return None

    def missing_label(self, q: Query, name: str, at: int, operand, scope: Set[str]) -> None:
        own = sorted(scope - set(TARGET_LABELS))
        picked = self.selected(operand) if operand is not None else []
        if len(picked) == 1:
            message = f"`{picked[0]}` has no label `{name}`"
        else:
            message = f"no series this part of the query reads has the label `{name}`"
        self.find(q, "E-TEL-009", message, at, label=name, candidates=own)

    def selected(self, e) -> List[str]:
        out = []

        def walk(n):
            if isinstance(n, P.Selector):
                name = self.family_of(n)
                if name and name not in out:
                    out.append(name)
            for v in vars(n).values() if hasattr(n, "__dict__") else []:
                if isinstance(v, list):
                    for x in v:
                        if hasattr(x, "__dict__") and not isinstance(x, P.Matcher):
                            walk(x)
                elif hasattr(v, "__dict__") and not isinstance(v, P.Matcher):
                    walk(v)
        walk(e)
        return out


# ---- files ---------------------------------------------------------------------------------------------------------

def files_under(paths: List[str]) -> List[str]:
    out = []
    for p in paths:
        if os.path.isdir(p):
            for dirpath, dirnames, names in os.walk(p):
                dirnames[:] = sorted(d for d in dirnames if not d.startswith("."))
                for n in sorted(names):
                    if n.endswith((".json", ".yml", ".yaml")):
                        out.append(os.path.join(dirpath, n))
        else:
            out.append(p)
    return out


class Files:
    """The files of one run: each read once, rules files followed from configurations, recording rules first."""

    def __init__(self, check: Check, shown, definition: dict):
        self.c = check
        self.shown = shown                 # path -> the name a record gives it
        self.d = definition
        self.seen: Set[str] = set()

    def unreadable(self, path: str, message: str, line: int = 1, column: int = 1) -> None:
        self.c.findings.append(Finding("E-TEL-011", message, self.shown(path), line, column,
                                       {"plan_line": line, "projection": "", "field": "", "location": "", "query": "", "offset": 0}))

    def stale(self, path: str, text: str, expected: str) -> bool:
        if G.same(text, expected):
            return False
        self.c.findings.append(Finding(
            "E-TEL-012", f"generated from {self.package_text()}, and the generator now writes a different file", self.shown(path), 1, 1,
            {"plan_line": 1, "projection": "", "field": os.path.basename(path), "location": "", "query": "", "offset": 0,
             "correction": "fortis metrics --out " + (os.path.dirname(self.shown(path)) or ".")}))
        return True

    def package_text(self) -> str:
        p = self.d["package"]
        return p["name"] + (f" {p['version']}" if p.get("version") else "")

    def run(self, paths: List[str]) -> None:
        loaded = []
        for path in files_under(paths):
            real = os.path.realpath(path)
            if real in self.seen:
                continue
            self.seen.add(real)
            loaded.append(path)
        parsed = []
        for path in loaded:
            item = self.load(path)
            if item is not None:
                parsed.append(item)
        # recording rules first, so a query anywhere may read what a rule records
        for path, kind, doc, text in list(parsed):
            if kind in ("config", "tests"):
                for extra in self.followed(path, doc):
                    item = self.load(extra)
                    if item is not None:
                        parsed.append(item)
        for path, kind, doc, text in parsed:
            if kind == "rules":
                self.recordings(path, doc)
        for path, kind, doc, text in parsed:
            self.c.summary.files += 1
            if G.generated(text) and kind in EXPECTED and self.stale(path, text, EXPECTED[kind](self.d)):
                continue
            getattr(self, kind)(path, doc)

    def followed(self, path: str, doc) -> List[str]:
        out = []
        rf = doc.get("rule_files") if isinstance(doc, Y.Mapping) else None
        if isinstance(rf, Y.Sequence):
            for item in rf.items:
                if isinstance(item, Y.Scalar):
                    pattern = os.path.join(os.path.dirname(path), item.value)
                    for found in sorted(glob.glob(pattern)) or [pattern]:
                        real = os.path.realpath(found)
                        if real not in self.seen:
                            self.seen.add(real)
                            out.append(found)
        return out

    def load(self, path: str):
        try:
            with open(path, encoding="utf-8") as f:
                text = f.read()
        except FileNotFoundError:
            self.unreadable(path, "no such file")
            return None
        except (OSError, UnicodeDecodeError) as e:
            self.unreadable(path, f"the file cannot be read: {e}")
            return None
        if text.startswith("﻿"):
            text = text[1:]
        if path.endswith(".json"):
            try:
                doc = json.loads(text)
            except ValueError as e:
                self.unreadable(path, f"not JSON: {e.msg}", getattr(e, "lineno", 1), getattr(e, "colno", 1))
                return None
            if isinstance(doc, dict) and doc.get("schema") == "fortis.telemetry/v1":
                return path, "definition", doc, text
            if isinstance(doc, dict) and isinstance(doc.get("dashboard"), dict):
                return path, "dashboard", (doc, "/dashboard", jsonpos.positions(text)), text
            if isinstance(doc, dict) and ("panels" in doc or "templating" in doc or "rows" in doc):
                return path, "dashboard", (doc, "", jsonpos.positions(text)), text
            self.unreadable(path, "not a Grafana dashboard: it has no panels or templating")
            return None
        try:
            doc = Y.read(text)
        except Y.YamlError as e:
            self.unreadable(path, f"not YAML this check can read: {e.message}", e.line, e.column)
            return None
        keys = doc.keys() if isinstance(doc, Y.Mapping) else []
        if "groups" in keys:
            return path, "rules", doc, text
        if "tests" in keys:
            return path, "tests", doc, text
        if "receivers" in keys or "exporters" in keys:
            return path, "collector", doc, text
        if keys and set(keys) & {"scrape_configs", "rule_files", "global", "alerting", "remote_write"}:
            return path, "config", doc, text
        self.unreadable(path, "not a dashboard, a rules file, a Prometheus configuration, a promtool test file or a collector configuration")
        return None

    # -- the kinds --------------------------------------------------------------------------------------------------

    def definition(self, path, doc) -> None:
        pass

    def collector(self, path, doc) -> None:
        pass

    def config(self, path, doc) -> None:
        pass

    def recordings(self, path, doc) -> None:
        for _, rule in self.rule_items(doc):
            rec, expr = rule.get("record"), rule.get("expr")
            if isinstance(rec, Y.Scalar):
                labels = ANY
                if isinstance(expr, Y.Scalar):
                    quiet = Check(self.c.d)
                    quiet.foreign, quiet.recorded = self.c.foreign, self.c.recorded
                    try:
                        labels = quiet.labels_of(P.parse(expr.value), Query(expr.value, "", 1, 1, "", ""))
                    except P.PromQLError:
                        labels = ANY
                extra = rule.get("labels")
                if labels is not ANY and isinstance(extra, Y.Mapping):
                    labels = labels | set(extra.keys())
                self.c.recorded[rec.value] = labels

    def rule_items(self, doc):
        groups = doc.get("groups")
        for gi, g in enumerate(groups.items if isinstance(groups, Y.Sequence) else []):
            rs = g.get("rules") if isinstance(g, Y.Mapping) else None
            for ri, r in enumerate(rs.items if isinstance(rs, Y.Sequence) else []):
                if isinstance(r, Y.Mapping):
                    yield (gi, ri), r

    def rules(self, path, doc) -> None:
        groups = doc.get("groups")
        if not isinstance(groups, Y.Sequence):
            self.unreadable(path, "`groups` is not a list of rule groups", doc.line, doc.column)
            return
        for (gi, ri), r in self.rule_items(doc):
            expr = r.get("expr")
            name = r.get("alert") or r.get("record")
            if not isinstance(expr, Y.Scalar):
                self.unreadable(path, "a rule without an `expr`", r.line, r.column)
                continue
            self.c.query(Query(expr.value, self.shown(path), expr.line, expr.column, f"groups[{gi}].rules[{ri}].expr",
                               name.value if isinstance(name, Y.Scalar) else ""))

    def tests(self, path, doc) -> None:
        tests = doc.get("tests")
        for ti, t in enumerate(tests.items if isinstance(tests, Y.Sequence) else []):
            if not isinstance(t, Y.Mapping):
                continue
            series = t.get("input_series")
            for si, s in enumerate(series.items if isinstance(series, Y.Sequence) else []):
                v = s.get("series") if isinstance(s, Y.Mapping) else None
                if isinstance(v, Y.Scalar):
                    self.c.query(Query(v.value, self.shown(path), v.line, v.column, f"tests[{ti}].input_series[{si}].series", "",
                                       series=True))
            exprs = t.get("promql_expr_test")
            for ei, e in enumerate(exprs.items if isinstance(exprs, Y.Sequence) else []):
                v = e.get("expr") if isinstance(e, Y.Mapping) else None
                if isinstance(v, Y.Scalar):
                    self.c.query(Query(v.value, self.shown(path), v.line, v.column, f"tests[{ti}].promql_expr_test[{ei}].expr", ""))

    def dashboard(self, path, item) -> None:
        doc, prefix, pos = item
        board = doc["dashboard"] if prefix else doc
        shown = self.shown(path)
        variables = {}
        kinds = {}                                       # a datasource variable's or input's name -> its plugin type
        for inp in doc.get("__inputs", []) if isinstance(doc.get("__inputs"), list) else []:
            if isinstance(inp, dict) and inp.get("type") == "datasource":
                kinds[inp.get("name", "")] = inp.get("pluginId", "")
        templating = board.get("templating", {}) if isinstance(board.get("templating"), dict) else {}
        listed = templating.get("list", []) if isinstance(templating.get("list"), list) else []
        for v in listed:
            if isinstance(v, dict) and isinstance(v.get("name"), str):
                variables[v["name"]] = v
                if v.get("type") == "datasource":
                    kinds[v["name"]] = v.get("query", "") if isinstance(v.get("query"), str) else ""

        def prometheus(ds) -> Optional[bool]:
            """Whether a datasource reference is Prometheus's; None when it does not say."""
            if ds is None:
                return None
            if isinstance(ds, str):
                m = re.fullmatch(r"\$\{?([A-Za-z0-9_]+)\}?", ds)
                if m and m.group(1) in kinds:
                    return kinds[m.group(1)] == "prometheus"
                return None if not ds.startswith("-- ") else False
            if isinstance(ds, dict):
                t = ds.get("type")
                if t:
                    return t == "prometheus"
                uid = str(ds.get("uid", ""))
                m = re.fullmatch(r"\$\{?([A-Za-z0-9_]+)\}?", uid)
                if m and m.group(1) in kinds:
                    return kinds[m.group(1)] == "prometheus"
                if uid.startswith("-- ") or uid in ("grafana", "__expr__"):
                    return False
            return None

        def query(text, pointer, projection, variable_query=False):
            line, col = pos.get(prefix + pointer, (1, 1))
            self.c.query(Query(text, shown, line, col, prefix + pointer, projection, variables, variable_query=variable_query))

        for i, v in enumerate(listed):
            if not isinstance(v, dict) or v.get("type") != "query" or prometheus(v.get("datasource")) is False:
                continue
            qv = v.get("query")
            if isinstance(qv, dict):
                qv, ptr = qv.get("query"), f"/templating/list/{i}/query/query"
            else:
                ptr = f"/templating/list/{i}/query"
            if isinstance(qv, str) and qv.strip():
                query(qv.strip(), ptr, f"variable {v.get('name', '')}", variable_query=True)
            elif isinstance(v.get("definition"), str) and v["definition"].strip():
                query(v["definition"].strip(), f"/templating/list/{i}/definition", f"variable {v.get('name', '')}", variable_query=True)

        annotations = board.get("annotations", {}) if isinstance(board.get("annotations"), dict) else {}
        for i, a in enumerate(annotations.get("list", []) if isinstance(annotations.get("list"), list) else []):
            if isinstance(a, dict) and isinstance(a.get("expr"), str) and a["expr"].strip():
                if prometheus(a.get("datasource")) is False:
                    self.c.summary.not_checked += 1
                    continue
                query(a["expr"], f"/annotations/list/{i}/expr", f"annotation {a.get('name', '')}")

        def panels(items, base):
            for i, p in enumerate(items if isinstance(items, list) else []):
                if not isinstance(p, dict):
                    continue
                ptr = f"{base}/{i}"
                ds = prometheus(p.get("datasource"))
                for j, t in enumerate(p.get("targets", []) if isinstance(p.get("targets"), list) else []):
                    if not isinstance(t, dict):
                        continue
                    own = prometheus(t.get("datasource")) if t.get("datasource") is not None else ds
                    if own is False:
                        self.c.summary.not_checked += 1
                        continue
                    if isinstance(t.get("expr"), str) and t["expr"].strip():
                        query(t["expr"], f"{ptr}/targets/{j}/expr", str(p.get("title", "")))
                panels(p.get("panels"), ptr + "/panels")

        panels(board.get("panels"), "/panels")
        for r, row in enumerate(board.get("rows", []) if isinstance(board.get("rows"), list) else []):
            if isinstance(row, dict):
                panels(row.get("panels"), f"/rows/{r}/panels")


EXPECTED = {
    "dashboard": G.dashboard,
    "rules": G.rules,
    "tests": G.rule_tests,
    "config": G.prometheus_config,
    "collector": G.collector,
    "definition": lambda d: __import__("telemetry.definition", fromlist=["dumps"]).dumps(d),
}


def check(definition: dict, paths: List[str], foreign: Optional[str] = None, shown=None) -> Tuple[List[dict], Summary]:
    """The records of the query check of `paths` against `definition`, in the order found, and the run's summary."""
    G.require_metrics(definition)
    c = Check(definition, foreign)
    Files(c, shown or (lambda p: p), definition).run(paths)
    return [f.record() for f in c.findings], c.summary
