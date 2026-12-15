"""A program's telemetry definition (Platform 6.8; PROG-PRD-66; X-1412): `fortis metrics --definitions [DIR|FILE.ft]`.

`derive(target)` reads a checked program, without running it, and states what it emits on every backend as one
`fortis.telemetry/v1` document (reference/schemas/telemetry.schema.json): the families `/metrics` serves with every
value of every label Fortis knows, the spans the host exports, the records the program writes, its endpoints,
resource and settings, and what an operator sets up to collect each signal. `text` renders it for a person,
`dumps` as its JSON. `unlisted` and `missing` compare a scrape with it, both ways: the truth check
(conformance/tools/telemetry_definition_check.py) and the live view use them, so the two cannot disagree.

The facts come from the program's declarations, read with the reference parser after the checkers have accepted it:
the `application` head (checker/heads.py), each route's aspect, the counted schemas and their fields' domains
(LR 13; E-APP-004 makes them finite), the models' tables, the `@observe` functions, the `log` statements and the
call that starts the host. The host's own names, help texts and buckets are interpreter/metrics.py's, which
fortis-runtime writes byte for byte. A domain the program cannot narrow is a superset, marked `exact: false`; one it
cannot bound at all is `open`. tests/cases/telemetry/definition.json holds the derivation's rows."""
from __future__ import annotations

import json
import os
import re
import sys
from dataclasses import dataclass, field
from typing import Dict, Iterable, List, Optional, Tuple

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
for _p in (ROOT, os.path.join(ROOT, "conformance", "tools")):
    if _p not in sys.path:
        sys.path.insert(0, _p)

import lexer  # noqa: E402
import tree as T  # noqa: E402

from interpreter import metrics as M  # noqa: E402

SCHEMA = "fortis.telemetry/v1"
METHODS = sorted(M.METHODS)                                     # the seven methods a label names, in text order
METRIC_METHODS = METHODS + ["other"]
SPAN_METHODS = METHODS + ["_OTHER"]
SPECIALISATIONS = {"get": "GET", "post": "POST", "put": "PUT", "patch": "PATCH", "delete": "DELETE"}
HTTP_BUCKETS = [le for le, _ in M.BUCKETS] + ["+Inf"]
CLIENT_BUCKETS = [le for le, _ in M.CLIENT_BUCKETS] + ["+Inf"]
OPERATIONAL = ("/health", "/ready", "/metrics")
# the statuses the host answers whatever the routes (interpreter/dispatch.py, fortis-runtime's dispatch.rs)
HOST_STATUSES = (400, 404, 405, 408, 411, 413, 414, 431, 500, 503)
# the failure codes the host gives (Platform 4.1, 6.6); a route that binds input adds the codec's
HOST_CODES = ("http.bad_body", "http.bad_path", "http.bad_query", "http.bad_request", "http.forbidden", "http.headers_too_large",
              "http.internal_error", "http.length_required", "http.method_not_allowed", "http.not_found", "http.not_ready",
              "http.rate_limited", "http.timeout", "http.too_large", "http.unauthorized", "http.uri_too_long")
CODEC_CODES = ("codec.invalid", "codec.unknown_field")
CODE_PATTERN = "[a-z_][a-z0-9_]*(\\.[a-z_][a-z0-9_]*)+"
DB_TABLELESS = ("CONNECT", "REACHABLE", "MIGRATE", "BEGIN", "COMMIT", "ROLLBACK")
DB_STATEMENTS = ("CREATE", "SELECT", "INSERT", "UPDATE", "DELETE", "OTHER")
SESSIONS_TABLE = "fortis_sessions"
GAUGES = [("service_ready", "1", "1 when the service is serving and every readiness check passes, else 0."),
          ("process_start_time_seconds", "s", "The time the process started, in seconds since the Unix epoch.")]
# a host statement: its function, level, message and fields, and whether a request's `Logger` writes it
HOST_STATEMENTS = [("host", "warn", "authentication refused", ["reason"], True, "authenticate"),
                   ("http", "warn", "invalid forwarded hop; using peer address", [], True, "proxies"),
                   ("http", "warn", "handler finished after request deadline", ["lateness_ns"], True, "always"),
                   ("http", "error", "session storage failed", [], True, "sessions"),
                   ("host", "error", "request still running at the shutdown deadline", [], True, "always")]
RECORD_FIELDS = {
    "access": ["kind", "request", "method", "route", "status", "duration", "failure?", "trace?", "client?", "scheme?", "timeout?", "rule"],
    "log": ["kind", "level", "message", "function", "fields?", "request?", "route?", "trace?", "rule"],
    "observation-frame": ["kind", "schema", "function", "fields", "outcome", "truncated", "start", "duration", "rule"],
    "observation-event": ["kind", "schema", "fields", "rule"],
    "runtime-failure": ["kind", "code", "message", "payload", "origin", "cause", "annotations", "reported_by", "rule"],
    "audit": ["kind", "event", "secret", "at"],
    "defect": ["kind", "class", "task", "rule"],
    "task-lifecycle": ["kind", "function", "state", "rule"],
    "task-completion": ["kind", "task", "outcome", "rule"],
    "buffer-overflow": ["kind", "bound", "dropped", "rule"],
}
# the jobs and schedules a head lists (Platform 5.5; X-1410): a run's record, and the host's own statements about a job,
# which name it (and the run) as a run's `Logger` does
JOB_RECORD = ["kind", "job", "trigger", "outcome", "run?", "attempt?", "duration?", "failure?", "retry?", "trace?", "rule"]
JOB_OUTCOMES = list(M.JOB_OUTCOMES)
JOB_STATEMENTS = [("host", "warn", "waiting runs dropped at shutdown", ["reason", "count"]),
                  ("host", "error", "job still running at the shutdown deadline", [])]
# the codes a run's span and record give besides the job's own failures
JOB_CODES = ("job.timeout", "runtime.defect")
STARTUP_CODES = ("config.invalid", "config.missing", "runtime.bad_limits", "runtime.bad_proxy", "runtime.bad_telemetry",
                 "runtime.port_unavailable", "runtime.shutdown_deadline")
SETTINGS = [
    {"name": "OTEL_EXPORTER_OTLP_ENDPOINT", "turns_on": "traces", "appends": "/v1/traces"},
    {"name": "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", "turns_on": "traces", "used_as_given": True},
    {"name": "OTEL_EXPORTER_OTLP_PROTOCOL", "values": ["http/json"], "default": "http/json"},
    {"name": "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL", "values": ["http/json"], "default": "http/json"},
    {"name": "OTEL_EXPORTER_OTLP_HEADERS", "secret": True},
    {"name": "OTEL_EXPORTER_OTLP_TRACES_HEADERS", "secret": True},
    {"name": "OTEL_EXPORTER_OTLP_TIMEOUT", "unit": "ms", "default": 10000},
    {"name": "OTEL_SERVICE_NAME"},
    {"name": "OTEL_TRACES_SAMPLER", "default": "parentbased_always_on",
     "values": ["always_on", "always_off", "traceidratio", "parentbased_always_on", "parentbased_always_off", "parentbased_traceidratio"]},
    {"name": "OTEL_TRACES_SAMPLER_ARG", "range": [0, 1], "default": "1"},
    {"name": "OTEL_SDK_DISABLED", "values": ["true", "false"]},
    {"name": "FORTIS_TELEMETRY", "meaning": "the privacy plan: which observation fields leave the process, as span attributes and in records"},
    {"name": "OTEL_RESOURCE_ATTRIBUTES", "ignored": True},
    {"name": "OTEL_METRICS_EXPORTER", "ignored": True},
    {"name": "OTEL_LOGS_EXPORTER", "ignored": True},
]


class DefinitionError(Exception):
    """A program the derivation cannot read (it did not check, or is not a Fortis program)."""


# ---- the program ---------------------------------------------------------------------------------------------------

@dataclass
class Decl:
    module: str
    kind: str
    name: str
    node: object
    exported: bool
    aspects: list


@dataclass
class Module:
    key: str
    file: str                 # as a record names it: relative to the package, `/` between folders
    text: str
    tree: object
    imports: List[dict] = field(default_factory=list)


@dataclass
class Program:
    name: str
    version: Optional[str]
    entry: str
    root: str                 # the package's folder, or the file's
    modules: Dict[str, Module]
    decls: List[Decl]
    package: bool = True      # False for a program that is a single file

    def declared(self, module: str, name: str) -> Optional[Decl]:
        """The declaration a name reaches from `module`: its own, then an import's, then the package's only one."""
        own = [d for d in self.decls if d.module == module and d.name == name]
        if own:
            return own[0]
        m = self.modules.get(module)
        for imp in (m.imports if m else []):
            if imp["members"] and name in imp["members"]:
                target = ".".join(imp["path"])
                for key in self.modules:
                    if target == key or target.endswith("." + key):
                        found = [d for d in self.decls if d.module == key and d.name == name]
                        if found:
                            return found[0]
        anywhere = [d for d in self.decls if d.name == name]
        return anywhere[0] if len(anywhere) == 1 else None

    def of_kind(self, kind: str) -> List[Decl]:
        return [d for d in self.decls if d.kind == kind]


def _parse(text: str):
    import parser as reference_parser
    return reference_parser.generated_module_parse(lexer.lex(text), "module")


def load(target: str) -> Program:
    """The program at `target`, a package's folder or a file: its modules' sources (not its tests), parsed."""
    target = os.path.abspath(target)
    if os.path.isdir(target):
        import project
        manifest = project.read_manifest(os.path.join(target, "project.yaml"))
        files = []
        src = os.path.join(target, "src")
        for dirpath, dirnames, names in os.walk(src):
            dirnames.sort()
            for n in sorted(names):
                if n.endswith(".ft"):
                    files.append(os.path.join(dirpath, n))
        modules = {}
        for f in files:
            rel = os.path.relpath(f, src).replace(os.sep, "/")
            key = rel[:-3].replace("/", ".")
            text = open(f, encoding="utf-8", newline="").read()
            modules[key] = Module(key, os.path.relpath(f, target).replace(os.sep, "/"), text, _parse(text))
        name, version, entry = manifest["name"], manifest.get("version"), manifest.get("entry") or "main"
    else:
        text = open(target, encoding="utf-8", newline="").read()
        stem = os.path.splitext(os.path.basename(target))[0]
        modules = {"main": Module("main", os.path.basename(target), text, _parse(text))}
        name, version, entry = stem, None, "main"
    decls = []
    for m in modules.values():
        m.imports = T.imports(m.tree)
        for d in T.declarations(m.tree):
            if d["name"]:
                decls.append(Decl(m.key, d["kind"], d["name"], d["node"], d["exported"], d["aspects"]))
    folder = os.path.isdir(target)
    return Program(name, version, entry, target if folder else os.path.dirname(target), modules, decls, folder)


# ---- reading declarations ------------------------------------------------------------------------------------------

def _text(node) -> str:
    return " ".join(t.text for t in T.tokens(node)) if node is not None else ""


def _string(tok_text: str) -> Optional[str]:
    if len(tok_text) >= 2 and tok_text[0] == '"' and tok_text[-1] == '"':
        try:
            return json.loads(tok_text)
        except ValueError:
            return tok_text[1:-1]
    return None


def aspect_name(use) -> str:
    ts = [t for t in T.direct_tokens(use) if t.text != "@"]
    return ".".join(t.text for t in ts if t.text not in ("(", ")")).split(".")[-1] if ts else ""


def aspect_args(use) -> Tuple[List[object], Dict[str, object]]:
    """The positional arguments and the named ones of an aspect application, as their `expr` nodes."""
    pos, named = [], {}
    arglist = T.child(use, "argList")
    for a in (T.children(arglist) if arglist is not None else []):
        if T.name(a) != "arg":
            continue
        ts = T.direct_tokens(a)
        expr = T.child(a, "expr")
        if len(ts) >= 2 and ts[1].text == ":" and ts[0].kind in ("LOWER", "KW"):
            named[ts[0].text] = expr
        else:
            pos.append(expr)
    return pos, named


def _members(cls) -> List[object]:
    out = []
    for member in T.children(cls.node):
        if T.name(member) == "enumMember":
            member = T.child(member, "classMember")
        if T.name(member) == "classMember":
            out.append(member)
    return out


def method_of(cls: Decl, name: str):
    for m in _members(cls):
        head = T.child(m, "methodHead")
        if head is not None and _text(T.child(head, "memberName")) == name:
            return m
    return None


def methods(cls: Decl) -> Iterable[Tuple[str, object]]:
    for m in _members(cls):
        head = T.child(m, "methodHead")
        if head is not None:
            yield _text(T.child(head, "memberName")), m


def fields_of(cls: Decl) -> List[Tuple[str, str, Optional[str]]]:
    """A class's fields: name, type as written and its initialiser's text."""
    out = []
    for m in _members(cls):
        f = T.child(m, "fieldDecl") or T.child(m, "injectDecl")
        if f is None:
            continue
        ts = T.direct_tokens(f)
        nm = next((t.text for t in ts if t.kind == "LOWER"), None)
        typ = _text(T.child(f, "type")).replace(" ", "")
        init = T.child(f, "constExpr") or T.child(f, "expr")
        out.append((nm, typ, _text(init) if init is not None else None))
    return out


def params(member) -> List[Tuple[str, str]]:
    head = T.child(member, "methodHead") or T.child(member, "funcHead")
    sig = T.find(head, "funcSignature") if head is not None else None
    plist = T.child(sig, "paramList") if sig is not None else None
    out = []
    for p in (T.children(plist) if plist is not None else []):
        if T.name(p) != "param":
            continue
        ts = T.tokens(p)
        nm = ts[0].text if ts else ""
        typ = _text(T.child(p, "type")).replace(" ", "")
        out.append((nm, typ))
    return out


def return_type(member) -> str:
    head = T.child(member, "methodHead") or T.child(member, "funcHead")
    sig = T.find(head, "funcSignature") if head is not None else None
    rt = T.child(sig, "returnType") if sig is not None else None
    return _text(rt).replace(" ", "")


def _map_pairs(expr) -> List[Tuple[str, str]]:
    """`{ Name: 404, Other: 503 }` as its (key, value) texts."""
    ts = [t.text for t in T.tokens(expr)] if expr is not None else []
    out = []
    for i, t in enumerate(ts):
        if t == ":" and 0 < i < len(ts) - 1:
            out.append((ts[i - 1], ts[i + 1]))
    return out


# ---- the parts of a service ----------------------------------------------------------------------------------------

@dataclass
class Route:
    method: str
    route: str
    handler: str
    page: bool
    auth: bool
    status: int
    failures: Dict[str, int]          # failure type -> status
    binds: bool                       # it binds a body, a query or a path value
    body: bool                        # it binds a body
    rate: bool                        # it has a rate limit
    host: bool = False                # an operational route the host answers


def qualified(module: str, *names: str) -> str:
    return ".".join((module,) + names)


def read_routes(prog: Program, head_module: str, head) -> Tuple[List[Route], bool]:
    routes, operations = [], False
    for ref in head.routes:
        if ref.parts == ["operations"]:
            operations = True
            continue
        if len(ref.parts) < 2:
            continue
        cls = prog.declared(head_module, ref.parts[-2])
        if cls is None or cls.kind != "class":
            raise DefinitionError(f"the route `{ref.text}` names no class this reading can find")
        member = method_of(cls, ref.parts[-1])
        if member is None:
            raise DefinitionError(f"the route `{ref.text}` names no method of `{cls.name}`")
        use = next((c for c in T.children(member) if T.name(c) == "aspectUse" and aspect_name(c) in SPECIALISATIONS or
                    (T.name(c) == "aspectUse" and aspect_name(c) == "http")), None)
        if use is None:
            raise DefinitionError(f"the route `{ref.text}` has no route aspect")
        pos, named = aspect_args(use)
        kind = aspect_name(use)
        method = SPECIALISATIONS.get(kind)
        if method is None:
            m = named.get("method")
            method = (_string(_text(m)) or _text(m).split(".")[-1]).upper() if m is not None else "GET"
        path = _string(_text(pos[0])) if pos else None
        if path is None:
            raise DefinitionError(f"the route `{ref.text}` has no literal template")
        rt = return_type(member)
        page = rt.startswith("Page") or rt.startswith("Html")
        status_expr = named.get("status")
        status = int(_text(status_expr)) if status_expr is not None and _text(status_expr).isdigit() else 200
        failures = {k: int(v) for k, v in _map_pairs(named.get("failures")) if v.isdigit()}
        ps = [(n, t) for n, t in params(member) if n != "self"]
        context = [(n, t) for n, t in ps if t in ("RequestContext",) or n == "who"]
        bound = [(n, t) for n, t in ps if (n, t) not in context]
        limits = _text(named.get("limits"))
        routes.append(Route(method, path, qualified(cls.module, cls.name, ref.parts[-1]), page, "auth" in named, status,
                            failures, bool(bound), method in ("POST", "PUT", "PATCH") and bool(bound), "rate" in limits))
    return routes, operations


def error_codes(prog: Program) -> Dict[str, str]:
    """Each `error` declaration's code, the program's and the kits' (reference/library/kits)."""
    out = {}
    for path in sorted(_kit_files()):
        for d in _kit_decls(path):
            if d[0] == "error":
                out.setdefault(d[1], d[2])
    for d in prog.of_kind("error"):
        code = _error_code(d.node)
        if code:
            out[d.name] = code
    return out


_KITS: Dict[str, list] = {}


def _kit_files() -> List[str]:
    folder = os.path.join(ROOT, "reference", "library", "kits")
    return [os.path.join(folder, n) for n in os.listdir(folder) if n.endswith(".ft")] if os.path.isdir(folder) else []


def _kit_decls(path: str) -> list:
    if path not in _KITS:
        try:
            mt = _parse(open(path, encoding="utf-8").read())
            _KITS[path] = [(d["kind"], d["name"], _error_code(d["node"]) if d["kind"] == "error" else None)
                           for d in T.declarations(mt) if d["name"]]
        except Exception:  # noqa: BLE001  (a kit this reading cannot parse names no codes)
            _KITS[path] = []
    return _KITS[path]


def _error_code(node) -> Optional[str]:
    ts = [t.text for t in T.tokens(node)]
    for i, t in enumerate(ts):
        if t == "code" and i + 2 < len(ts) and ts[i + 1] == ":":
            return _string(ts[i + 2])
    return None


def field_domain(prog: Program, module: str, typ: str) -> Optional[List[str]]:
    """The label values of a counted field's type (LR 13): `false`, `true`; an enum's variants in declaration order;
    each integer of a refinement; or None when this reading cannot list them."""
    typ = typ.replace(" ", "")
    if typ == "Bool":
        return ["false", "true"]
    m = re.fullmatch(r"Int<(-?\d+)\.\.(-?\d+)>", typ)
    if m:
        lo, hi = int(m.group(1)), int(m.group(2))
        return [str(i) for i in range(lo, hi + 1)] if hi - lo < 64 else None
    d = prog.declared(module, typ)
    if d is not None and d.kind == "enum":
        return [T.tokens(c)[0].text for c in T.children(d.node)
                if T.name(c) == "enumMember" and T.tokens(c) and T.tokens(c)[0].kind == "UPPER"]
    if d is not None and d.kind == "type":
        ts = [t.text for t in T.tokens(d.node)]
        if "=" in ts:
            return field_domain(prog, d.module, "".join(ts[ts.index("=") + 1:]))
    return None


def observation_fields(d: Decl) -> List[Tuple[str, str]]:
    out = []
    for item in [c for c in T.children(d.node) if T.is_node(c) and T.name(c) == "observationItem"]:
        ws = [x.text for x in T.tokens(item)]
        if len(ws) > 2 and ws[1] == ":" and ws[0] not in ("version", "encoding"):
            out.append((ws[0], "".join(ws[2:ws.index("required")] if "required" in ws else ws[2:])))
    return out


def observation_version(d: Decl) -> int:
    for item in [c for c in T.children(d.node) if T.is_node(c) and T.name(c) == "observationItem"]:
        ws = [x.text for x in T.tokens(item)]
        if ws and ws[0] == "version" and len(ws) > 2:
            return int(ws[2])
    return 1


def doc_comment(prog: Program, d: Decl) -> Optional[str]:
    """The `//` lines right above a declaration."""
    tok = T.first_token(d.node)
    if tok is None:
        return None
    lines = prog.modules[d.module].text.split("\n")
    out, i = [], tok.line - 2
    while i >= 0 and lines[i].strip().startswith("//"):
        out.insert(0, lines[i].strip()[2:].strip())
        i -= 1
    return " ".join(out) if out else None


def functions(prog: Program) -> Iterable[Tuple[str, object]]:
    """Every function and method with its module-qualified name, as a span or a record names it."""
    for d in prog.decls:
        if d.kind == "func":
            yield qualified(d.module, d.name), d.node, d.aspects
        elif d.kind == "class":
            for name, member in methods(d):
                yield qualified(d.module, d.name, name), member, [c for c in T.children(member) if T.name(c) == "aspectUse"]


def record_sites(prog: Program) -> Dict[str, List[str]]:
    """Schema -> the functions whose `record` statements write it."""
    out: Dict[str, List[str]] = {}
    for name, node, _ in functions(prog):
        for stmt in T.find_all(node, "recordStmt"):
            ts = [t.text for t in T.tokens(stmt)]
            if len(ts) > 1:
                out.setdefault(ts[1].split(".")[-1], [])
                if name not in out[ts[1].split(".")[-1]]:
                    out[ts[1].split(".")[-1]].append(name)
    return out


def observed(prog: Program) -> List[Tuple[str, str]]:
    """(function, schema) for each `@observe(Schema)`."""
    out = []
    for name, _, aspects in functions(prog):
        for use in aspects:
            if aspect_name(use) == "observe":
                pos, _ = aspect_args(use)
                if pos:
                    out.append((name, _text(pos[0]).split(".")[-1].strip()))
    return out


def span_qualified(prog: Program, name: str) -> str:
    """An observed activation's span name (Platform 6.6; X-1071): the declaration qualified by its module, whose name
    in a package is the package's name before the module's path; a program that is a single file is `main`."""
    return f"{prog.name}.{name}" if prog.package else name


LOG_CALL = re.compile(r"\b(request\s*\.\s*)?log\s*\.\s*(info|warn|error)\s*\(")


def log_statements(prog: Program) -> List[dict]:
    """Each `log.info|warn|error(...)` and `request.log.*(...)` in the program's modules, by its tokens."""
    out = []
    for name, node, _ in functions(prog):
        ts = T.tokens(node)
        for i in range(len(ts) - 3):
            request = ts[i].text == "request" and i + 2 < len(ts) and ts[i + 1].text == "." and ts[i + 2].text == "log"
            j = i + 2 if request else i
            if ts[j].text != "log" or (not request and i > 0 and ts[i - 1].text == "."):
                continue
            if j + 3 >= len(ts) or ts[j + 1].text != "." or ts[j + 2].text not in ("info", "warn", "error") or ts[j + 3].text != "(":
                continue
            level, k, depth, args, current = ts[j + 2].text, j + 4, 1, [], []
            while k < len(ts) and depth:
                t = ts[k]
                if t.text in ("(", "[", "{"):
                    depth += 1
                elif t.text in (")", "]", "}"):
                    depth -= 1
                    if depth == 0:
                        break
                if t.text == "," and depth == 1:
                    args.append(current)
                    current = []
                else:
                    current.append(t)
                k += 1
            if current:
                args.append(current)
            message = _message(args[0]) if args else ""
            names = [a[0].text for a in args[1:] if len(a) > 1 and a[1].text == ":"]
            module = name.split(".")[0]
            # the record names the function or method by its own name (interpreter/http_host.py `logger_record`)
            out.append({"function": name.split(".")[-1], "level": level, "message": message, "fields": names, "request": request,
                        "at": f"{prog.modules[module].file}:{ts[i].line}", "declaration": name})
        out += _run_log_statements(prog, name, node)
    return out


def _run_log_statements(prog: Program, name: str, node) -> List[dict]:
    """Each `run.log.info|warn|error(...)` of a job whose `run` is its `TaskContext` (Platform 5.5; X-1410): the record
    carries the job's name and the run's ID, as a request's `Logger` adds its ID and route."""
    contexts = set()
    head = T.child(node, "methodHead") or T.child(node, "funcHead") or node
    sig = T.find(head, "funcSignature")
    for prm in (T.find_all(sig, "param") if sig is not None else []):
        ts = [t.text for t in T.tokens(prm)]
        # `run: TaskContext`, or `run: jobs.TaskContext` through a module alias
        if len(ts) >= 3 and ts[1] == ":" and ts[-1] == "TaskContext":
            contexts.add(ts[0])
    out = []
    if not contexts:
        return out
    ts = T.tokens(node)
    for i in range(len(ts) - 5):
        if ts[i].text not in contexts or ts[i + 1].text != "." or ts[i + 2].text != "log" or ts[i + 3].text != ".":
            continue
        if ts[i + 4].text not in ("info", "warn", "error") or ts[i + 5].text != "(":
            continue
        level, k, depth, args, current = ts[i + 4].text, i + 6, 1, [], []
        while k < len(ts) and depth:
            t = ts[k]
            if t.text in ("(", "[", "{"):
                depth += 1
            elif t.text in (")", "]", "}"):
                depth -= 1
                if depth == 0:
                    break
            if t.text == "," and depth == 1:
                args.append(current)
                current = []
            else:
                current.append(t)
            k += 1
        if current:
            args.append(current)
        module = name.split(".")[0]
        out.append({"function": name.split(".")[-1], "level": level, "message": _message(args[0]) if args else "",
                    "fields": [a[0].text for a in args[1:] if len(a) > 1 and a[1].text == ":"], "request": False, "job": True,
                    "at": f"{prog.modules[module].file}:{ts[i].line}", "declaration": name})
    return out


def jobs_of(prog: Program, module: str, head) -> List[dict]:
    """The jobs and schedules the head lists in `jobs:` (Platform 5.5; X-1410), in its order: each one's
    module-qualified name, as records, metrics, spans and `TaskContext.job` give it, whether it is a `job` or a
    `schedule`, and its `retry:` attempts (None when they are not a literal)."""
    out = []
    for ref in getattr(head, "jobs", None) or []:
        parts = ref.parts
        if len(parts) >= 2 and parts[-2][:1].isupper():
            cls = prog.declared(module, parts[-2])
            member = method_of(cls, parts[-1]) if cls is not None and cls.kind == "class" else None
            if member is None:
                continue
            decl, aspects = qualified(cls.module, cls.name, parts[-1]), [c for c in T.children(member) if T.name(c) == "aspectUse"]
        else:
            d = prog.declared(module, parts[-1])
            if d is None or d.kind != "func":
                continue
            decl, aspects = qualified(d.module, d.name), d.aspects
        use = next((u for u in aspects if aspect_name(u) in ("job", "schedule")), None)
        if use is None:
            continue
        _, named = aspect_args(use)
        attempts = 1
        if "retry" in named:
            m = re.search(r"\battempts\s*:\s*([0-9_]+)\b", _text(named["retry"]))
            attempts = int(m.group(1).replace("_", "")) if m else None
        out.append({"name": span_qualified(prog, decl), "kind": aspect_name(use), "attempts": attempts})
    return out


def _message(arg) -> str:
    if len(arg) == 1:
        s = _string(arg[0].text)
        if s is not None:
            return re.sub(r"\$\{[^}]*\}", "{}", s)
    return "{}"


def models(prog: Program) -> List[Decl]:
    """The `model` heads (the Data kit's; Platform 5.1)."""
    return [d for d in prog.decls if d.kind == "head" and any(t.text == "model" for t in T.direct_tokens(d.node))]


def tables(prog: Program) -> List[str]:
    out = []
    for d in models(prog):
        ts = [t.text for t in T.tokens(d.node)]
        for i, t in enumerate(ts):
            if t == "table" and i + 2 < len(ts) and ts[i + 1] == ":":
                s = _string(ts[i + 2])
                if s and s not in out:
                    out.append(s)
    return out


def migration_tables(prog: Program) -> List[str]:
    out = []
    folder = os.path.join(prog.root, "migrations")
    for n in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
        if n.endswith(".sql"):
            sql = open(os.path.join(folder, n), encoding="utf-8").read()
            for m in re.finditer(r"(?i)\bcreate\s+(?:unique\s+)?(?:table|index)\s+(?:if\s+not\s+exists\s+)?([A-Za-z_][A-Za-z0-9_]*)(?:\s+on\s+([A-Za-z_][A-Za-z0-9_]*))?", sql):
                for t in (m.group(1), m.group(2)):
                    if t and t not in out:
                        out.append(t)
    return out


def uses(prog: Program, module_path: str) -> bool:
    return any(".".join(i["path"]) == module_path or ".".join(i["path"]).startswith(module_path + ".")
               for m in prog.modules.values() for i in m.imports)


def calls(prog: Program, method: str) -> bool:
    return any(re.search(r"\.\s*" + re.escape(method) + r"\s*\(", m.text) for m in prog.modules.values())


# ---- listening -----------------------------------------------------------------------------------------------------

def start_call(prog: Program, head_name: str):
    """The `Head.run(...)` or `Head.start(...)` call, with the module whose `main` makes it."""
    for m in prog.modules.values():
        ts = T.tokens(m.tree)
        for i in range(len(ts) - 3):
            if ts[i].text == head_name and ts[i + 1].text == "." and ts[i + 2].text in ("run", "start") and ts[i + 3].text == "(":
                k, depth, args, current = i + 4, 1, [], []
                while k < len(ts) and depth:
                    t = ts[k]
                    if t.text in ("(", "[", "{"):
                        depth += 1
                    elif t.text in (")", "]", "}"):
                        depth -= 1
                        if depth == 0:
                            break
                    if t.text == "," and depth == 1:
                        args.append(current)
                        current = []
                    else:
                        current.append(t)
                    k += 1
                if current:
                    args.append(current)
                named = {a[0].text: a[2:] for a in args if len(a) > 2 and a[1].text == ":"}
                return m, named
    return None, {}


def _snake(name: str) -> str:
    return M.snake(name)


def source_of(prog: Program, module: Module, expr, default) -> Optional[dict]:
    """Where an address or a port comes from (the schema's `source`)."""
    if expr is None:
        return {"from": "default", "value": default}
    words = [t.text for t in expr]
    if len(words) == 1:
        if words[0].isdigit():
            return {"from": "literal", "value": int(words[0])}
        s = _string(words[0])
        if s is not None:
            return {"from": "literal", "value": s}
    if len(words) == 3 and words[1] == ".":
        binding, fname = words[0], words[2]
        m = re.search(r"\blet\s+" + re.escape(binding) + r"\s*:\s*([A-Z][A-Za-z0-9_]*)\s*=\s*Config\s*\.\s*load\b", module.text)
        if m:
            cls = prog.declared(module.key, m.group(1))
            if cls is not None and cls.kind == "class":
                out = {"from": "configuration", "class": qualified(cls.module, cls.name), "field": fname,
                       "setting": "APP__" + _snake(fname).upper(), "flag": "--" + _snake(fname).replace("_", "-")}
                init = next((i for n, _, i in fields_of(cls) if n == fname), None)
                if init is not None:
                    if init.isdigit():
                        out["value"] = int(init)
                    elif _string(init) is not None:
                        out["value"] = _string(init)
                return out
    return None


# ---- the definition ------------------------------------------------------------------------------------------------

def label(name: str, values: List[str], exact: bool) -> dict:
    return {"name": name, "values": values, "exact": exact}


def derive(target: str, toolchain: str) -> dict:
    """The telemetry definition of the program at `target` (a package's folder or a file), which has checked."""
    from checker import heads
    prog = load(target)
    found = [(m, h) for m in prog.modules.values() for h, _ in heads.heads_of_tree(m.tree)]
    package = {"name": prog.name}
    if prog.version:
        package["version"] = prog.version
    package["entry"] = prog.entry
    doc = {"schema": SCHEMA, "toolchain": toolchain, "package": package}
    if not found:
        return _batch(prog, doc)
    module, head = found[0]
    return _service(prog, doc, module, head)


def _codes_of(prog: Program, routes: List[Route]) -> List[str]:
    known = error_codes(prog)
    out = set(HOST_CODES)
    if any(r.binds for r in routes):
        out |= set(CODEC_CODES)
    for r in routes:
        for k in r.failures:
            if k in known:
                out.add(known[k])
    return sorted(out)


def _statuses(routes: List[Route], files: bool, sessions: bool, operations: bool = False) -> List[int]:
    out = set(HOST_STATUSES)
    # `/health`, `/ready` and `/metrics` answer 200, whatever the routes answer (D-2741)
    if operations:
        out.add(200)
    if files:
        out.add(304)
    for r in routes:
        out.add(r.status)
        out |= set(r.failures.values())
        if r.auth:
            out |= {401, 403}
            if r.page:
                out.add(303)
        if r.page and r.method != "GET":
            out |= {303, 403}
        if r.binds:
            out |= {415, 422} if r.body else {422}
        if r.rate:
            out.add(429)
    if sessions:
        out |= {303, 403}
    return sorted(out)


def _service(prog: Program, doc: dict, module: Module, head) -> dict:
    routes, operations = read_routes(prog, module.key, head)
    files = head.files is not None
    state = prog.declared(module.key, head.state.parts[-1]) if head.state else None
    databases = [n for n, t, _ in fields_of(state) if t.split("[")[0] == "Database"] if state is not None and state.kind == "class" else []
    sessions = uses(prog, "fortis.security.sessions")
    data = uses(prog, "fortis.data") or bool(databases)
    starter, named = start_call(prog, head.name)
    # a rate limit on a route, or on the server through the start call's `limits:` (Platform 4.1)
    rate = any(r.rate for r in routes) or "rate" in " ".join(t.text for t in named.get("limits", []))
    route_values = []
    for r in routes:
        if r.route not in route_values:
            route_values.append(r.route)
    if operations:
        route_values += list(OPERATIONAL)
    if files:
        route_values.append("files")
    route_values.append("unmatched")
    statuses = _statuses(routes, files, sessions, operations)
    if rate:
        statuses = sorted(set(statuses) | {429})
    codes = _codes_of(prog, routes)
    service_routes = [{"method": r.method, "route": r.route, "handler": r.handler, "page": r.page, "auth": r.auth, "status": r.status,
                       **({"failures": sorted(set(r.failures.values()))} if r.failures else {})} for r in routes]
    if operations:
        service_routes += [{"method": "GET", "route": p, "handler": "host", "page": False, "auth": False, "status": 200} for p in OPERATIONAL]
    listens = {"address": source_of(prog, starter, named.get("address"), "127.0.0.1") if starter else None,
               "port": source_of(prog, starter, named.get("port"), 8080) if starter else None,
               "https": "when main passes tls:" if "tls" in named else "never"}
    doc["service"] = {"head": head.name, "module": module.key, "name": {"default": head.name, "setting": "OTEL_SERVICE_NAME"},
                      "listens": listens, "routes": service_routes, "operations": operations, "files": head.files}
    checks = [qualified(state.module, state.name, f) + ".reachable()" for f in databases] if state is not None else []
    for ref in head.readiness:
        cls = prog.declared(module.key, ref.parts[-2]) if len(ref.parts) >= 2 else None
        checks.append(qualified(cls.module, cls.name, ref.parts[-1]) + "()" if cls is not None else qualified(module.key, *ref.parts) + "()")
    if operations:
        doc["endpoints"] = {"metrics": {"path": "/metrics", "format": "prometheus-text-0.0.4", "content_type": "text/plain; version=0.0.4"},
                            "health": {"path": "/health", "ok": 200},
                            "ready": {"path": "/ready", "ok": 200, "not_ready": 503, "code": "http.not_ready", "checks": checks}}
    else:
        doc["endpoints"] = {"metrics": None, "health": None, "ready": None,
                            "absent_because": "the head's routes: do not list operations (Platform 2.3, 4.1)"}
    method_label = label("method", METRIC_METHODS, True)
    route_label = label("route", route_values, True)
    families = []
    if operations:
        families += [
            _family(M.HTTP[0], "{request}", "always", "host", [method_label, route_label, label("status", [str(s) for s in statuses], False)]),
            dict(_family(M.HTTP[1], "s", "always", "host", [method_label, route_label]), buckets=HTTP_BUCKETS, series=["_bucket", "_sum", "_count"]),
            _family(M.HTTP[2], "{request}", "always", "host", [route_label]),
            _family(M.HTTP[3], "{request}", "always", "host", [route_label, {"name": "code", "open": {"pattern": CODE_PATTERN, "known": codes}}]),
        ]
        jobs = jobs_of(prog, module.key, head)
        if jobs:
            # after HTTP's, only when the head lists jobs, every series from the start (Platform 5.5, 6.6; X-1410)
            names = label("name", [j["name"] for j in jobs], True)
            # every job's series of every outcome is served from the start, at zero (interpreter/metrics.py `set_jobs`)
            outcomes = label("outcome", sorted(JOB_OUTCOMES), True)
            families += [
                _family(M.JOBS[0], "{run}", "always", "host", [names, outcomes]),
                dict(_family(M.JOBS[1], "s", "always", "host", [names]), buckets=HTTP_BUCKETS, series=["_bucket", "_sum", "_count"]),
                _family(M.JOBS[2], "{run}", "always", "host", [names]),
                _family(M.JOBS[3], "{run}", "always", "host", [names]),
            ]
        families += _counters(prog, module.key, head)
        tables_used = _tables(prog, sessions)
        if data:
            operations_used = ["CONNECT"]
            if databases or calls(prog, "reachable"):
                operations_used.append("REACHABLE")
            if calls(prog, "migrate"):
                operations_used.append("MIGRATE")
            operations_used += ["BEGIN", "COMMIT", "ROLLBACK"] + list(DB_STATEMENTS)
            families.append(dict(_family((M.CLIENT_FAMILIES[0][0], "histogram", M.CLIENT_FAMILIES[0][1]), "s", "once it has a series", "fortis.data",
                                         [label("system", ["sqlite"], True), label("operation", sorted(operations_used), False),
                                          label("collection", [""] + sorted(tables_used), False)]),
                                 buckets=CLIENT_BUCKETS, series=["_bucket", "_sum", "_count"]))
        if uses(prog, "fortis.http.client"):
            families.append(dict(_family((M.CLIENT_FAMILIES[1][0], "histogram", M.CLIENT_FAMILIES[1][1]), "s", "once it has a series", "fortis.http.client",
                                         [label("method", METRIC_METHODS, True), {"name": "server_address", "open": {"bound": 64, "overflow": "other", "known": []}},
                                          {"name": "status", "open": {"pattern": "[1-5][0-9][0-9]|error"}}]),
                                 buckets=CLIENT_BUCKETS, series=["_bucket", "_sum", "_count"]))
            # the connections the client holds and opens (Platform 4.6.1, 6.6; X-1420)
            address = {"name": "server_address", "open": {"bound": 64, "overflow": "other", "known": []}}
            families.append(_family(M.CONNECTION_FAMILIES[0], "{connection}", "once it has a series", "fortis.http.client",
                                    [address, label("state", ["active", "idle"], True)]))
            families.append(_family(M.CONNECTION_FAMILIES[1], "{connection}", "once it has a series", "fortis.http.client",
                                    [dict(address)]))
        if uses(prog, "fortis.mail"):
            families.append(dict(_family((M.MAIL_FAMILY[0], "histogram", M.MAIL_FAMILY[1]), "s", "once it has a series", "fortis.mail",
                                         [{"name": "server_address", "open": {"bound": 64, "overflow": "other", "known": []}},
                                          label("outcome", ["deferred", "failed", "rejected", "sent"], True)]),
                                 buckets=CLIENT_BUCKETS, series=["_bucket", "_sum", "_count"]))
        families.append(_family(("telemetry_spans_dropped_total", "counter", "Spans dropped before export."), "{span}", "when tracing is enabled", "host", []))
        for name, unit, help_ in GAUGES:
            families.append(_family((name, "gauge", help_), unit, "always", "host", []))
    doc["metrics"] = families
    jobs = jobs_of(prog, module.key, head)
    doc["traces"] = _traces(prog, head, route_values, statuses, codes, data, sessions, doc["toolchain"], jobs)
    doc["records"] = _records(prog, routes, codes, data, sessions, head, service=True, jobs=jobs)
    doc["exit"] = [{"status": 0, "meaning": "stopped after SIGTERM, every request drained" + (", the waiting runs dropped" if jobs else "")},
                   {"status": 1, "meaning": "main failed, or a handler " + ("or a run " if jobs else "") + "outlived shutdownDeadline (runtime.shutdown_deadline)"},
                   {"status": 3, "meaning": "a defect"}]
    doc["settings"] = [dict(s, default=head.name) if s["name"] == "OTEL_SERVICE_NAME" else s for s in SETTINGS]
    port = listens["port"]
    address = listens["address"]
    target = None
    if port is not None and "value" in port and address is not None and "value" in address:
        host = address["value"]
        target = f"http://{'127.0.0.1' if host in ('0.0.0.0', '::') else host}:{port['value']}/metrics"
    collect = []
    if operations:
        m = {"signal": "metrics", "how": "scrape /metrics"}
        if target:
            m["target"] = target
        collect.append(m)
    else:
        collect.append({"signal": "metrics", "how": "none", "why": "no /metrics: list operations in the head's routes:"})
    collect.append({"signal": "traces", "how": "an OTLP/HTTP receiver that accepts JSON at /v1/traces", "set": ["OTEL_EXPORTER_OTLP_ENDPOINT"]})
    collect.append({"signal": "records", "how": "standard error, JSON lines when it is not a terminal"})
    if operations:
        collect.append({"signal": "probes", "how": "/health for liveness, /ready for readiness"})
    else:
        collect.append({"signal": "probes", "how": "none", "why": "no /health or /ready: list operations in the head's routes:"})
    doc["collect"] = collect
    return doc


def _tables(prog: Program, sessions: bool) -> List[str]:
    out = tables(prog) + [t for t in migration_tables(prog) if t not in tables(prog)]
    if sessions and SESSIONS_TABLE not in out:
        out.append(SESSIONS_TABLE)
    return out


def _family(spec, unit, present, source, labels) -> dict:
    name, kind, help_ = spec
    return {"name": name, "type": kind, "unit": unit, "help": help_, "present": present, "source": source, "labels": labels}


def _counters(prog: Program, module: str, head) -> List[dict]:
    sites = record_sites(prog)
    out = []
    for ref in head.metrics:
        d = prog.declared(module, ref.parts[-1])
        if d is None or d.kind != "observation":
            continue
        labels = []
        for fname, ftype in observation_fields(d):
            values = field_domain(prog, d.module, ftype)
            lab = {"name": _snake(fname)}
            if values is None:
                lab["open"] = {"bound": 64}
            else:
                lab.update(values=values, exact=True)
            lab.update(field=fname, type=ftype)
            labels.append(lab)
        fam = _family((_snake(d.name) + "_total", "counter", "Events recorded."), "{event}", "once it has a series",
                      f"metrics: {d.name}.v{observation_version(d)}", labels)
        fam["schema"] = d.name
        fam["recorded_in"] = sites.get(d.name, [])
        comment = doc_comment(prog, d)
        if comment:
            fam["doc"] = comment
        out.append(fam)
    return sorted(out, key=lambda f: f["name"])


def _traces(prog, head, route_values, statuses, codes, data, sessions, toolchain, jobs=()) -> dict:
    spans = [{"kind": "SERVER", "name": "{http.request.method} {http.route}", "parent": ["none", "remote"],
              "status": "ERROR when http.response.status_code is 5xx",
              "attributes": [{"key": "http.request.method", "type": "string", "values": SPAN_METHODS, "exact": True},
                             {"key": "http.route", "type": "string", "values": route_values, "exact": True},
                             {"key": "http.response.status_code", "type": "int", "values": statuses, "exact": False},
                             {"key": "url.scheme", "type": "string", "values": ["http", "https"], "exact": False},
                             {"key": "network.protocol.version", "type": "string", "values": ["1.0", "1.1"], "exact": False},
                             {"key": "error.type", "type": "string", "open": {"pattern": CODE_PATTERN, "known": codes},
                              "when": "http.response.status_code is 5xx"}]}]
    schemas = {d.name: d for d in prog.of_kind("observation")}
    for function, schema in observed(prog):
        d = schemas.get(schema)
        identity = f"{schema}.v{observation_version(d)}" if d else schema
        attrs = [{"key": "fortis.schema", "type": "string", "values": [identity], "exact": True}]
        for fname, ftype in (observation_fields(d) if d else []):
            values = field_domain(prog, d.module, ftype)
            a = {"key": "observation." + fname, "type": "string"}
            a.update({"values": values, "exact": False} if values is not None else {"open": {}})
            a["when"] = f"the FORTIS_TELEMETRY plan permits {schema}.{fname}"
            attrs.append(a)
        attrs.append({"key": "error.type", "type": "string", "values": ["failure"], "exact": False, "when": "a failure escapes the activation"})
        spans.append({"kind": "INTERNAL", "name": span_qualified(prog, function), "parent": ["SERVER", "INTERNAL", "none"],
                      "status": "ERROR, error.type failure, when a failure escapes the activation", "attributes": attrs})
    if jobs:
        # each attempt of a run (Platform 5.5, 6.6; X-1410): a child of the span that enqueued it, a request's or a
        # run's; a schedule's run starts a trace
        most = max((j["attempts"] or 100) for j in jobs)
        triggers = sorted({"queue" if j["kind"] == "job" else "schedule" for j in jobs})
        spans.append({"kind": "INTERNAL", "name": "job {fortis.job.name}", "parent": ["SERVER", "INTERNAL", "none"],
                      "status": "ERROR, error.type the failure's code, when the attempt fails",
                      "attributes": [{"key": "fortis.job.name", "type": "string", "values": [j["name"] for j in jobs], "exact": True},
                                     {"key": "fortis.job.attempt", "type": "int", "values": list(range(1, most + 1)), "exact": False},
                                     {"key": "fortis.job.trigger", "type": "string", "values": triggers, "exact": True},
                                     {"key": "error.type", "type": "string", "open": {"pattern": CODE_PATTERN, "known": list(JOB_CODES)},
                                      "when": "the attempt fails"}]})
    if data:
        spans.append({"kind": "CLIENT", "name": "{db.operation.name} {db.collection.name}", "parent": ["SERVER", "INTERNAL", "none"],
                      "attributes": [{"key": "db.system.name", "type": "string", "values": ["sqlite"], "exact": True},
                                     {"key": "db.operation.name", "type": "string", "values": sorted(DB_TABLELESS + DB_STATEMENTS), "exact": False},
                                     {"key": "db.collection.name", "type": "string", "values": sorted(_tables(prog, sessions)), "exact": False,
                                      "when": "the operation has a table"}]})
    if uses(prog, "fortis.http.client"):
        spans.append({"kind": "CLIENT", "name": "{http.request.method}", "parent": ["SERVER", "INTERNAL", "none"],
                      "attributes": [{"key": "http.request.method", "type": "string", "values": SPAN_METHODS, "exact": True},
                                     {"key": "server.address", "type": "string", "open": {}},
                                     {"key": "server.port", "type": "int", "open": {}},
                                     {"key": "url.scheme", "type": "string", "values": ["http", "https"], "exact": False},
                                     {"key": "http.response.status_code", "type": "int", "open": {"pattern": "[1-5][0-9][0-9]"},
                                      "when": "a response arrived"}]})
    if uses(prog, "fortis.mail"):
        spans.append({"kind": "CLIENT", "name": "mail send", "parent": ["SERVER", "INTERNAL", "none"],
                      "status": "ERROR, error.type the failure's code, when the send fails",
                      "attributes": [{"key": "server.address", "type": "string", "open": {}},
                                     {"key": "server.port", "type": "int", "open": {}},
                                     {"key": "fortis.mail.recipients", "type": "int", "open": {}},
                                     {"key": "fortis.mail.message_id", "type": "string", "open": {"pattern": "[0-9a-f]{32}@.+"}},
                                     {"key": "error.type", "type": "string", "open": {"pattern": "(mail|network)\\.[a-z_]+"},
                                      "when": "the send fails"}]})
    resource = [{"key": "service.name", "default": head.name, "setting": "OTEL_SERVICE_NAME"}]
    if prog.version:
        resource.append({"key": "service.version", "value": prog.version})
    # the SDK is the toolchain that derives the definition and builds the program (interpreter/tracing.py `sdk_version`)
    resource += [{"key": "service.instance.id", "open": {"pattern": "[0-9a-f]{32}"}}, {"key": "telemetry.sdk.name", "value": "fortis"},
                 {"key": "telemetry.sdk.version", "value": toolchain}]
    conventions = _conventions()
    return {"protocol": "http/json", "path": "/v1/traces", "scope": "fortis", "conventions": conventions, "resource": resource, "spans": spans}


def _conventions() -> dict:
    text = open(os.path.join(ROOT, "library", "fortis", "compatibility.yaml"), encoding="utf-8").read()
    def pick(key):
        m = re.search(r"^\s+" + re.escape(key) + r":\s*\"?([^\"\n]+)\"?", text, re.M)
        return m.group(1).strip() if m else ""
    return {"otlp": pick("otlp"), "semantic_conventions": pick("semantic-conventions"), "trace_context": pick("trace-context")}


def _records(prog: Program, routes, codes, data, sessions, head, service: bool, jobs=()) -> List[dict]:
    out = []
    if service:
        out.append({"kind": "access", "fields": RECORD_FIELDS["access"], "every": "request",
                    "values": {"route": "as http.route", "status": "as http.response.status_code", "failure": "as the code label"}})
    if jobs:
        out.append({"kind": "job", "fields": JOB_RECORD, "every": "attempt of a run, and each skipped occurrence of a schedule",
                    "values": {"job": [j["name"] for j in jobs], "trigger": sorted({"queue" if j["kind"] == "job" else "schedule" for j in jobs}),
                               "outcome": sorted(JOB_OUTCOMES), "failure": "as error.type of the run's span"}})
    statements = [dict({"function": s["function"], "level": s["level"], "message": s["message"], "fields": s["fields"],
                        "request": s["request"], "at": s["at"], "declaration": s["declaration"]}, **({"job": True} if s.get("job") else {}))
                  for s in log_statements(prog)]
    if service:
        auth = any(r.auth for r in routes)
        for function, level, message, fields_, request, when in HOST_STATEMENTS:
            if when == "always" or (when == "authenticate" and auth) or (when == "sessions" and sessions) or when == "proxies":
                statements.append({"function": function, "level": level, "message": message, "fields": fields_, "request": request, "at": "host"})
        if jobs:
            for function, level, message, fields_ in JOB_STATEMENTS:
                statements.append({"function": function, "level": level, "message": message, "fields": fields_, "request": False, "job": True, "at": "host"})
    if statements:
        # a run's records add the job's name and the run's ID (X-1410)
        fields = RECORD_FIELDS["log"] if not jobs else [f for f in RECORD_FIELDS["log"] if f != "rule"] + ["job?", "run?", "rule"]
        out.append({"kind": "log", "fields": fields, "statements": statements})
    schemas = {d.name: d for d in prog.of_kind("observation")}
    frames: Dict[str, List[str]] = {}
    for function, schema in observed(prog):
        frames.setdefault(schema, []).append(function)
    if frames:
        out.append({"kind": "observation-frame", "fields": RECORD_FIELDS["observation-frame"],
                    "observations": [{"schema": f"{s}.v{observation_version(schemas[s])}" if s in schemas else s, "functions": fs,
                                      "fields": [n for n, _ in observation_fields(schemas[s])] if s in schemas else []}
                                     for s, fs in sorted(frames.items())]})
    sites = record_sites(prog)
    if sites:
        out.append({"kind": "observation-event", "fields": RECORD_FIELDS["observation-event"],
                    "observations": [{"schema": f"{s}.v{observation_version(schemas[s])}" if s in schemas else s, "functions": fs,
                                      "fields": [n for n, _ in observation_fields(schemas[s])] if s in schemas else []}
                                     for s, fs in sorted(sites.items())]})
    # a failing `main`, and each function with a `report` statement, as the record's `reported_by` names it
    reporting = {name.split(".")[-1] for name, node, _ in functions(prog)
                 if any(T.direct_tokens(st)[:1] and T.direct_tokens(st)[0].text == "report" for st in T.find_all(node, "statement"))}
    reporters = ["main"] + sorted(reporting - {"main"})
    out.append({"kind": "runtime-failure", "fields": RECORD_FIELDS["runtime-failure"], "reported_by": reporters})
    if any("reveal" in m.text for m in prog.modules.values()):
        out.append({"kind": "audit", "fields": RECORD_FIELDS["audit"], "values": {"event": ["secret.reveal"]}})
    out.append({"kind": "defect", "fields": RECORD_FIELDS["defect"]})
    out.append({"kind": "buffer-overflow", "fields": RECORD_FIELDS["buffer-overflow"]})
    return out


def _batch(prog: Program, doc: dict) -> dict:
    doc["service"] = None
    doc["endpoints"] = {"metrics": None, "health": None, "ready": None, "absent_because": "no application head: the program runs and ends"}
    doc["metrics"] = []
    doc["traces"] = None
    doc["records"] = _records(prog, [], [], False, False, None, service=False)
    doc["exit"] = [{"status": 0, "meaning": "main returned"},
                   {"status": 1, "meaning": "main failed: the runtime-failure record with reported_by main"},
                   {"status": 2, "meaning": "a dynamic check stopped it"},
                   {"status": 3, "meaning": "a defect: its defect record"}]
    doc["settings"] = []
    doc["collect"] = [{"signal": "records", "how": "standard error, JSON lines when it is not a terminal"},
                      {"signal": "exit status", "how": "the scheduler that runs it: cron, a systemd timer, a CI job"}]
    return doc


def dumps(definition: dict) -> str:
    """The definition's JSON: two-space indentation, keys in the schema's order, a final newline."""
    return json.dumps(definition, indent=2, ensure_ascii=False) + "\n"


# ---- drift: a scrape against the definition ------------------------------------------------------------------------

def _allowed(lab: dict, value: str) -> bool:
    if "values" in lab:
        return value in lab["values"]
    o = lab.get("open", {})
    if "pattern" in o and not re.fullmatch(o["pattern"], value):
        return value == o.get("overflow")
    return True


def unlisted(definition: dict, exposition) -> List[str]:
    """Each series of a scrape (telemetry/exposition.py's `Exposition`) that the definition does not list: a family it
    does not have, or of another type, a label name its family does not have, or a value outside its label's domain.
    An open label with a bound also counts its distinct values."""
    families = {f["name"]: f for f in definition.get("metrics", [])}
    out = []
    seen: Dict[Tuple[str, str], set] = {}
    for fam, sample in exposition.samples():
        f = families.get(fam.name)
        if f is None or (fam.typed and fam.type != f["type"]):
            out.append(sample.key())
            continue
        labels = {lab["name"]: lab for lab in f["labels"]}
        if f["type"] == "histogram" and sample.name == f["name"] + "_bucket":
            labels["le"] = {"name": "le", "values": f.get("buckets", []), "exact": True}
        names = [k for k, _ in sample.labels]
        if sorted(names) != sorted(labels) or not all(_allowed(labels[k], v) for k, v in sample.labels):
            out.append(sample.key())
            continue
        for k, v in sample.labels:
            bound = labels[k].get("open", {}).get("bound")
            if bound is not None and v != labels[k]["open"].get("overflow"):
                values = seen.setdefault((f["name"], k), set())
                values.add(v)
                if len(values) > bound:
                    out.append(sample.key())
    return out


def missing(definition: dict, exposition) -> List[str]:
    """Each family the definition marks `always` that the scrape does not have."""
    have = set(exposition.names())
    return [f["name"] for f in definition.get("metrics", []) if f["present"] == "always" and f["name"] not in have]


# ---- text ----------------------------------------------------------------------------------------------------------

def _values(lab: dict) -> str:
    if "values" in lab:
        shown = " ".join(v if v else '""' for v in lab["values"])
        return shown + ("" if lab.get("exact", True) else " (at most these)")
    o = lab.get("open", {})
    parts = []
    if o.get("known"):
        parts.append("known: " + " ".join(str(k) for k in o["known"]))
    if "pattern" in o:
        parts.append(f"any matching {o['pattern']}")
    if "bound" in o:
        parts.append(f"at most {o['bound']} values" + (f", then {o['overflow']}" if "overflow" in o else ""))
    return "; ".join(parts) or "open"


def text(d: dict) -> str:
    """The definition for a person: the same facts in the same order."""
    out = []
    pkg = d["package"]
    title = pkg["name"] + (f" {pkg['version']}" if "version" in pkg else "")
    s = d["service"]
    if s is None:
        out.append(f"{title}: no application head; the program runs and ends")
        out.append("  serves nothing, exports no spans")
    else:
        out.append(f"{title}: application {s['head']} (module {s['module']})")
        port, address = s["listens"]["port"], s["listens"]["address"]
        where = _source_text(address, "address") + ", port " + _source_text(port, "port")
        out.append(f"  listens on {where}; https {s['listens']['https']}")
        e = d["endpoints"]
        if e["metrics"]:
            checks = e["ready"]["checks"]
            out.append("  serves /metrics (Prometheus text 0.0.4), /health, /ready" + (f" (checks: {', '.join(checks)})" if checks else ""))
        else:
            out.append(f"  serves no /metrics, /health or /ready: {e['absent_because']}")
    if d["metrics"]:
        out.append("")
        out.append("Metrics on /metrics")
        for f in d["metrics"]:
            out.append(f"  {f['name']}: {f['type']}, {f['present']}. {f['help']}")
            if f.get("schema"):
                out.append(f"    {f['source'][len('metrics: '):]}, recorded in {', '.join(f.get('recorded_in') or ['no function'])}")
            if f["type"] == "histogram":
                out.append(f"    {'le':<14} {' '.join(f['buckets'])}; read it through _bucket, _sum, _count")
            for lab in f["labels"]:
                out.append(f"    {lab['name']:<14} {_values(lab)}")
    t = d["traces"]
    if t is not None:
        out.append("")
        c = t["conventions"]
        out.append(f"Spans over OTLP/HTTP JSON to {t['path']} (scope {t['scope']}; OTLP {c['otlp']}, semantic conventions {c['semantic_conventions']})")
        for sp in t["spans"]:
            keys = ", ".join(a["key"] for a in sp["attributes"])
            out.append(f"  {sp['kind']:<9} {sp['name']}: {keys}" + (f"; {sp['status']}" if sp.get("status") else ""))
        res = []
        for r in t["resource"]:
            if "value" in r:
                res.append(f"{r['key']} {r['value']}")
            elif "default" in r:
                res.append(f"{r['key']} {r['default']} ({r['setting']})")
            else:
                res.append(r["key"])
        out.append("  resource  " + ", ".join(res))
    out.append("")
    out.append("Records on standard error (JSON lines when it is not a terminal)")
    for r in d["records"]:
        if r["kind"] == "log":
            out.append(f"  {'log':<20}{len(r['statements'])} statements:")
            for st in r["statements"]:
                fields_ = f" ({', '.join(st['fields'])})" if st["fields"] else ""
                out.append(f"    {st['level']:<6}{json.dumps(st['message'], ensure_ascii=False)}{fields_} in {st['function']}, at {st['at']}")
        elif "observations" in r:
            for o in r["observations"]:
                out.append(f"  {r['kind']:<20}{o['schema']}, from {', '.join(o['functions'])}")
        elif r["kind"] == "runtime-failure":
            out.append(f"  {'runtime-failure':<20}reported by {', '.join(r['reported_by'])}")
        else:
            fields_ = ", ".join(x.rstrip("?") for x in r["fields"] if x not in ("kind", "rule"))
            out.append(f"  {r['kind']:<20}{fields_}")
    out.append("")
    out.append("Exit status")
    for e in d["exit"]:
        out.append(f"  {e['status']}  {e['meaning']}")
    out.append("")
    out.append("To collect it")
    for c in d["collect"]:
        how = c["how"] + (f": {c['target']}" if c.get("target") else "") + (f", set {', '.join(c['set'])}" if c.get("set") else "")
        if c.get("why"):
            how += f" ({c['why']})"
        out.append(f"  {c['signal']:<12} {how}")
    return "\n".join(out) + "\n"


def _source_text(src: Optional[dict], what: str) -> str:
    if src is None:
        return f"an {what} known only when it runs" if what == "address" else f"a {what} known only when it runs"
    if src["from"] == "configuration":
        given = f" (default {src['value']})" if "value" in src else ""
        return f"{src['class']}.{src['field']}{given}, {src['setting']} or {src['flag']}"
    return str(src.get("value"))
