"""The interpreter's side of the HTTP kit's dispatcher (interpreter/dispatch.py; v0.3 R5, R10, R11, R20; X-920 to
X-922): the route table of a program's `application` head, and the program's values behind each route.

`ProgramHost(it, state)` reads the head the module declares (checker/heads.py reads it the same way), follows its
`routes:` entries by declaration (a function, `Type.method`, a `Routes.of` constant, the kit's `operations`, `health`,
`ready` and `metrics`), and reads each endpoint's application of the kit's aspects: its method and template, `status:`,
`responses:`, `failures:`, `auth:` and `lenient:`. Each parameter is bound from one place (Platform 4.1): a
`RequestContext` or `Logger` the host mints, the caller (`who`, a type implementing `Identity`), the path, the query
string or the body. `dispatch` answers a request through the shared dispatcher; the host's server loop
(`interpreter/server.py`, R1) reads requests off sockets and calls it."""
from __future__ import annotations

import secrets
import sys
import time
from typing import Any, Dict, List, Optional

import tree as tree_mod
from lexer import Token
from tree import children, direct_tokens, find, name, tokens

from checker import heads
from checker.http import SPECIALISATIONS, literal_text, parse_template, use_args, limit_fields
from interpreter import dispatch as d
from interpreter import jsonwire, output, records, sessions, data, request_limits as rl
from interpreter.executor import CancelSignal, DefectSignal, task_of_its_own
from interpreter.values import ClassInfo, EnumValue, Failure, FortisError, Instance, VOID

# the failure code of a request whose handler stopped on a defect or a dynamic check (D-1039)
RUNTIME_DEFECT = "runtime.defect"

KIT_ENDPOINTS ={"health": ("/health", "health"), "ready": ("/ready", "ready"), "metrics": ("/metrics", "metrics")}

# the values the host mints for a request (LR 11.6): their classes are the kit's, which no program declares
REQUEST_CONTEXT = ClassInfo("RequestContext", {"id": None, "route": None, "log": None}, {"id": True, "route": True, "log": True}, {})
LOGGER = ClassInfo("Logger", {}, {}, {})
LOGGER.request_logger = True


def request_context(rid: str, template: str) -> Instance:
    log = Instance(LOGGER, {"request": rid, "route": template})
    request = sessions.current()
    session = Instance(ClassInfo("Session", {}, {}, {}), {"handle": request.handle if request else ""})
    csrf = Instance(ClassInfo("CsrfToken", {}, {}, {}), {"value": request.token if request else ""})
    session.cls.intrinsic = "Session"; csrf.cls.intrinsic = "CsrfToken"
    return Instance(REQUEST_CONTEXT, {"id": rid, "route": template, "log": log, "session": session, "csrf": csrf})


# what the job adapter mints for a run and for each request or run that enqueues (Platform 5.5; LR 11.6; X-1410)
TASK_CONTEXT = ClassInfo("TaskContext", {"id": None, "job": None, "attempt": None, "log": None}, {"id": True, "job": True, "attempt": True, "log": True}, {})
QUEUE = ClassInfo("Queue", {}, {}, {})
QUEUE.intrinsic = "Queue"


def task_context(run_id: str, name: str, attempt: int) -> Instance:
    """A run's `TaskContext`: its ID, the job's name, the attempt and a logger whose records carry `job` and `run`."""
    log = Instance(LOGGER, {"job": name, "run": run_id})
    return Instance(TASK_CONTEXT, {"id": run_id, "job": name, "attempt": attempt, "log": log})


def logger_record(it, logger: Instance, level: str, args) -> None:
    """`request.log.info(message, field: value, ...)`: a `log` record carrying the request's ID and route (R11); a
    run's (`run.log.info(...)`) carries the job's name and the run's ID (Platform 5.5)."""
    from interpreter.values import display
    message = display(args[0][1]) if args else ""
    fields = {n: records.field_text(jsonwire.codec.to_text(v)) for n, v in args[1:]}
    where = it.stack[-1] if it.stack else "main"
    if "job" in logger.fields:
        it.emit(records.job_log(level, message, where, fields, logger.fields["job"], logger.fields["run"]))
        return
    it.emit(records.request_log(level, message, where, fields, logger.fields["request"], logger.fields["route"]))


class JobEnd:
    """A job or schedule the head lists (Platform 5.5): its function, whether it is a method of the state's type, and
    each parameter's place: `payload` (decoded from the run's wire text), `task` (the run's `TaskContext`) or `queue`
    (with its payload's type name)."""

    def __init__(self, spec, head, body, method: bool, aspects, params, payload_desc):
        self.spec, self.head, self.body, self.method, self.aspects = spec, head, body, method, aspects
        self.params, self.payload_desc = params, payload_desc


class Endpoint:
    def __init__(self, kind: str):
        self.kind = kind
        self.head = self.body = None
        self.method = False
        self.aspects: list = []
        self.descs: List[Any] = []
        self.auth = None
        self.label = ""
        self.page = False
        self.queues: Dict[str, str] = {}               # a `Queue[T]` parameter's name -> T's name (X-1410)
        self.coercions: Dict[int, Any] = {}    # a coerced parameter's place -> its coercion (LR 8.5; X-1413)


def head_module(it, state=None):
    """The tree of the module whose `application` head the host serves. In a package, the module whose head's `run` or
    `start` makes the call, since `main` starts an application by calling one (Platform 2.3; D-2401), as fortis_mir's
    `Program::application_for` chooses; for a call the program makes itself, the module whose head names the type of
    `state` (the value `run` or `start` was given); else the running module's own, or the first that declares one. A
    test in another module of the package, such as one under `tests/`, starts the application its call names (R13;
    D-1057)."""
    if getattr(it, "link", None) is None:
        return it.module
    declaring = [m for m in it.link.modules.values() if heads.heads_of_tree(m.tree)]
    caller = it.lifecycle[-1] if getattr(it, "lifecycle", None) else None
    held = state.cls.name if isinstance(state, Instance) else getattr(state, "enum", None)
    named = [m for m in declaring if caller is not None and heads.heads_of_tree(m.tree)[0][0].name == caller]
    for m in named or declaring:
        head = heads.heads_of_tree(m.tree)[0][0]
        if head.state is not None and held is not None and it.link.key(m.key, head.state.parts[-1]) == held:
            return m.tree
    if named:
        return named[0].tree
    if heads.heads_of_tree(it.module):
        return it.module
    return declaring[0].tree if declaring else it.module


def holds_authority(desc) -> bool:
    """Whether a value of the type that this codec descriptor describes is, or holds at any depth, an authority, which is made
    from no request (LR 11.6; D-2346): the checker's `contains_authority`, over the descriptor."""
    if isinstance(desc, tuple) and desc and desc[0] == "lazy":
        return False      # a type reached again through an indirection: the enclosing description holds its fields (D-2720)
    if isinstance(desc, (tuple, list)):
        return any(holds_authority(x) for x in desc)
    if isinstance(desc, dict):
        return any(holds_authority(x) for x in desc.values())
    return "Authority" in (getattr(desc, "implements", None) or ())


KEYS_UNAVAILABLE = "auth.keys_unavailable"     # an issuer's key set past its grace (design-auth 0.2; X-1417)


class ProgramHost:
    """The program's routes and values; `state` is the value the head's `state:` names (what `main` passes to `run`)."""

    def __init__(self, it, state=None, authenticator=False, clock=None):
        """`authenticator` is the `fortis.security.Authenticator` `run(authenticate:)` was given (R19; X-929), which
        `dispatch` asks for the caller of a request to an endpoint with `auth:`, or a bool: whether one was given, the
        caller then coming from `dispatch`'s `identity` (the dispatcher's own tests)."""
        self.it, self.state, self.clock = it, state, clock
        self.authenticator_value = authenticator if not isinstance(authenticator, bool) and authenticator is not None else None
        authenticator = authenticator if isinstance(authenticator, bool) else authenticator is not None
        self.module_tree = head_module(it, state)
        found = [h for h, _ in heads.heads_of_tree(self.module_tree)]
        if not found:
            raise ValueError("the module declares no application head")
        self.head = found[0]
        self.routes: List[d.Route] = []
        self.ends: List[Endpoint] = []
        self.kit_names = self._kit_imports()
        seen: set = set()
        self.scope = self._scope_of(self.module_tree)
        for ref in self.head.routes:
            self._add(ref.parts, seen, self.scope)
        self.host = d.Host(self.routes, it.metrics, "serving", authenticator)
        # the jobs and schedules the head lists (Platform 5.5; X-1410), and their runner once the server starts
        self.job_ends: List[JobEnd] = []
        for ref in getattr(self.head, "jobs", None) or []:
            self._add_job(ref.parts, self.scope)
        self.runner = None
        from interpreter import files
        # this head's `files:` (Platform 4.2; X-1366), read before the program started: never another application's
        self.files = files.of_program(it).get(id(self.module_tree))

    # ---- names --------------------------------------------------------------------------------------------------
    def _scope_of(self, tree_) -> Dict[str, str]:
        """The names a module of the package sees, each to its program key (`interpreter/link.py`): its own, those it
        imports, and `alias.name` for a module it imports whole. Empty for a single file."""
        link = getattr(self.it, "link", None)
        for m in (link.modules.values() if link is not None else []):
            if m.tree is tree_:
                return m.scope
        return {}

    @staticmethod
    def _resolved(parts: List[str], scope: Dict[str, str]) -> List[str]:
        """A route's or check's name as the program keys it: a member of a module imported whole (`s.Shelf.item`,
        `s.extras`) is that module's declaration, as a plain name is the one the module sees (D-1111)."""
        if len(parts) >= 2 and f"{parts[0]}.{parts[1]}" in scope:
            return [scope[f"{parts[0]}.{parts[1]}"]] + list(parts[2:])
        if parts and parts[0] in scope:
            return [scope[parts[0]]] + list(parts[1:])
        return list(parts)

    def _scope_declaring(self, key: str) -> Dict[str, str]:
        """The scope of the module that declares the program's `key` (a route group, read where it is declared)."""
        link = getattr(self.it, "link", None)
        for m in (link.modules.values() if link is not None else []):
            if any(dd["name"] and link.key(m.key, dd["name"]) == key for dd in tree_mod.declarations(m.tree)):
                return m.scope
        return {}

    # ---- the route table -------------------------------------------------------------------------------------------
    def _kit_imports(self) -> Dict[str, str]:
        """Names imported from `fortis.http.server`, by the name the module uses."""
        out = {}
        for imp in tree_mod.imports(self.module_tree):
            if ".".join(imp["path"]) == "fortis.http.server":
                for m in imp["members"] or []:
                    out[m] = m
        return out

    def _add(self, parts: List[str], seen: set, scope: Dict[str, str]):
        raw = ".".join(parts)
        if parts and self.kit_names.get(parts[0]) is None:
            parts = self._resolved(parts, scope)
        key = ".".join(parts)
        if key in seen:
            return
        seen.add(key)
        it = self.it
        if len(parts) == 1:
            n = parts[0]
            if n not in it.funcs and n not in it.const_nodes and self.kit_names.get(n) == "operations":
                for k in ("health", "ready", "metrics"):
                    self._add_kit(k)
                return
            if n not in it.funcs and n not in it.const_nodes and self.kit_names.get(n) in KIT_ENDPOINTS:
                self._add_kit(n)
                return
            if n in it.const_nodes:
                where = self._scope_declaring(n) or scope
                for arg in self._group_args(it.const_nodes[n]):
                    self._add([t.text for t in tokens(arg) if t.text != "."], seen, where)
                return
            if n in it.funcs:
                head, body = it.funcs[n]
                self._add_endpoint(n, head, body, it.func_aspects.get(n, []), False)
                return
        if len(parts) == 2 and parts[0] in it.classes:
            cls = it.classes[parts[0]]
            head, body = cls.methods[parts[1]][:2]
            self._add_endpoint(key, head, body, self._method_aspects(cls, parts[1]), True)
            return
        raise ValueError(f"route `{raw}` names no endpoint the interpreter can find")

    def _group_args(self, expr):
        for n in tree_mod.walk(expr):
            al = [c for c in children(n) if name(c) in ("argList", "constArgList")]
            if al and [t.text for t in tokens(n)][:4] == ["Routes", ".", "of", "("]:
                return [c for c in children(al[0]) if name(c) in ("arg", "constArg")]
        return []

    def _method_aspects(self, cls: ClassInfo, method: str):
        for m in children(cls.node):
            head = find(m, "methodHead") if not isinstance(m, Token) else None
            if head is not None and tokens(find(head, "memberName"))[0].text == method:
                return [u for u in children(m) if name(u) == "aspectUse"]
        return []

    def _add_kit(self, n: str):
        template, kind = KIT_ENDPOINTS[n]
        e = Endpoint(kind)
        e.label = n
        self.ends.append(e)
        self.routes.append(d.Route("GET", template, [("literal", template[1:])], kind))

    def _add_endpoint(self, label: str, head, body, aspects, is_method: bool):
        it = self.it
        use = next((u for u in aspects if direct_tokens(u)[1].text in SPECIALISATIONS or direct_tokens(u)[1].text == "http"), None)
        if use is None:
            raise ValueError(f"`{label}` carries no aspect of the HTTP kit")
        args = use_args(use)
        aname = direct_tokens(use)[1].text
        method = SPECIALISATIONS.get(aname)
        if method is None:
            method = next((tokens(e)[-1].text for k, e in args if k == "method"), "GET")
        path_e = next((e for k, e in args if k == "path"), None) or next((e for k, e in args if k is None), None)
        template = literal_text(path_e)
        segs, _ = parse_template(template)
        named = {k: e for k, e in args if k}
        if "observe" in named and [t.text for t in tokens(named["observe"])] != ["null"]:
            if not hasattr(it, "http_schemas"):
                it.http_schemas = {}
            it.http_schemas[id(head)] = tokens(named["observe"])[0].text
        e = Endpoint("handler")
        e.label, e.head, e.body, e.method, e.aspects = label, head, body, is_method, aspects
        e.fallback = tokens(named["fallback"])[-1].text if "fallback" in named and tokens(named["fallback"])[-1].kind == "UPPER" else None
        from interpreter.type_facts import optional_site
        e.page = optional_site(it.head_files.get(id(head), it.file), head) in it.page_endpoints
        e.body_bytes = None
        if "limits" in named:
            from checker.http import limit_value
            from interpreter.eval import Env
            env = Env(it.globals)
            env.module = it.head_module.get(id(head), env.module)
            def evaluate(value):
                value = limit_value(value, lambda key: None)
                if tokens(value)[0].text == "{":
                    return {k: evaluate(v) for k, v in limit_fields(value)}
                return it.eval(value, env)
            value = evaluate(named["limits"])
            if isinstance(value, dict):
                value.setdefault("bodyBytes", 8388608)
            e.limits = rl.from_value(value)
            e.body_bytes = e.limits.body_bytes
        status = int(tokens(named["status"])[0].text) if "status" in named else 200
        failures = []
        if "failures" in named:
            failures = [(it.errors[k].code, s) for k, s in self._map_literal(named["failures"])]
        responses = self._map_literal(named["responses"]) if "responses" in named else []
        lenient = {k for k, v in self._map_literal(named["lenient"], values=False)} if "lenient" in named else set()
        if "auth" in named and [t.text for t in tokens(named["auth"])] != ["null"]:
            e.auth = it.eval(named["auth"], it.globals)
        params = []
        domains = {}
        for pname, tnode in self._params(head):
            # a coerced parameter is bound by its accepted type, its coercion's parameter type (LR 8.5; Platform 4.1)
            coercion = it.coercion_of(head, pname)
            if coercion is not None:
                e.coercions[len(params)] = coercion
                tnode = self._accepted(coercion, tnode)
            tname = next((t.text for t in tokens(tnode) if t.kind == "UPPER"), "")
            if tname in ("RequestContext", "Logger"):
                e.descs.append(None)
                params.append(d.Param(pname, "context"))
                continue
            if tname == "Queue" and tname not in it.classes:
                # the job adapter mints it for the request, as it mints the context (Platform 5.5; X-1410)
                e.descs.append(None)
                e.queues[pname] = self._queue_payload(tnode)
                params.append(d.Param(pname, "context"))
                continue
            if tname in it.classes and "Identity" in getattr(it.classes[tname], "implements", []):
                e.descs.append(None)
                params.append(d.Param(pname, "who"))
                continue
            if tname == "Form" and it.enums.get("Form") is it.web_form:
                from interpreter import web_adapter
                desc = web_adapter.form_desc(it, tnode)
            else:
                desc = it.type_desc(tnode)
            e.descs.append(desc)
            optional, inner = (True, desc[1]) if desc[0] == "opt" else (False, desc)
            place = "path" if any(k == "param" and v == pname for k, v in segs) else "query" if (method in ("GET", "DELETE") or (method == "HEAD" and e.page)) else "body"
            scalar = self._scalar(inner)
            # nor is a class of the program that implements the kit's `ServerContext`, which the server cannot make (Platform 4.1; D-2355)
            if holds_authority(desc) or tname in it.classes and "ServerContext" in getattr(it.classes[tname], "implements", []):
                scalar = "never"
            elif place == "body":
                scalar = "json"
            params.append(d.Param(pname, place, scalar, optional, False, pname in lenient))
            if place == "path":
                domains[pname] = self._domain(inner)
        body_params = [p for p, de in zip(params, e.descs) if p.place == "body"]
        if len(body_params) == 1:
            de = e.descs[params.index(body_params[0])]
            body_params[0].whole = (de[1] if de[0] == "opt" else de)[0] == "class"
        segments = [("literal", v) if k == "literal" else ("param", (v, domains.get(v, {"string": [None, None]}))) for k, v in segs]
        self.ends.append(e)
        from interpreter import web_adapter
        upload = any(de is not None and web_adapter.upload(de) for de in e.descs)     # an upload route (X-1408)
        from checker.http import scopes_of
        scopes = scopes_of(named.get("scopes"))         # `scopes:`, the scopes the credential must hold (X-1417)
        self.routes.append(d.Route(method, template, segments, "handler", params, status, responses, failures, e.auth is not None, getattr(e, "limits", rl.Limits()), e.page, upload, scopes))

    def _params(self, head):
        sig = find(head, "funcSignature")
        pl = find(sig, "paramList") if sig is not None else None
        out = []
        for p in ([c for c in children(pl) if name(c) == "param"] if pl is not None else []):
            if find(p, "selfParam") is not None:
                continue
            ts = [t for t in direct_tokens(p) if t.text != "..."]
            out.append((ts[0].text, find(p, "type")))
        return out

    def _accepted(self, coercion, written):
        """The type node of a coercion's parameter, what a request carries for the parameter it coerces (LR 8.5): the
        written type's for a coercion with no head of its own here (the library's, whose types no request binds)."""
        head = getattr(coercion, "head", None)
        found = self._params(head) if head is not None else []
        return found[0][1] if found and found[0][1] is not None else written

    def _coerce(self, ri: int, e: Endpoint, vals: list):
        """Each coerced parameter's coercion, in parameter order, on its decoded value (LR 8.5; Platform 4.1): the
        values the handler's call takes past its coercions, by name. A failure is the binding's: what was coerced
        before it ends, and the dispatcher answers 422 naming the parameter."""
        given = {}
        done = []
        for pi, coercion in sorted(e.coercions.items()):
            pname = self.routes[ri].params[pi].name
            r, owned = self.it.run_coercion(coercion, vals[pi][1])
            if isinstance(r, Failure):
                for value, held in reversed(done):
                    if held:
                        self.it.announce_drop(value)
                raise d.HandlerFailed(r.code, pname)
            given[pname] = (r, owned)
            done.append((r, owned))
            vals[pi] = (None, r)
        return given

    @staticmethod
    def _map_literal(e, values: bool = True):
        """`{ Key: value, ... }` as [(key, value)]; the values are integers, or `true` for `lenient:`."""
        inner = [t for t in tokens(e)[1:-1] if t.kind != "NL"]
        out = []
        i = 0
        while i + 2 < len(inner):
            k, v = inner[i], inner[i + 2]
            if values:
                out.append((k.text, int(v.text.replace("_", ""))))
            elif v.text == "true":
                out.append((k.text, True))
            i += 4
        return out

    @staticmethod
    def _scalar(desc) -> str:
        k = desc[0]
        if k == "newtype":
            return ProgramHost._scalar(desc[2])
        return {"int": "int", "bool": "bool", "string": "text", "enum": "text", "scalar": "text"}.get(k, "json")

    def _domain(self, desc) -> dict:
        k = desc[0]
        if k == "newtype":
            inner = self._domain(desc[2])
            if "int" in inner and (desc[3] is not None or desc[4] is not None):
                return {"int": [desc[3] if desc[3] is not None else inner["int"][0], desc[4] if desc[4] is not None else inner["int"][1]]}
            return inner
        if k == "int":
            lo = desc[3] if len(desc) > 3 and desc[3] is not None else desc[1]
            hi = desc[4] if len(desc) > 4 and desc[4] is not None else desc[2]
            return {"int": [lo, hi]}
        if k == "bool":
            return {"bool": True}
        if k == "enum":
            return {"enum": sorted(desc[1].variants)}
        return {"string": [desc[1], desc[2]]} if k == "string" else {"string": [None, None]}

    # ---- the dispatcher's backend ------------------------------------------------------------------------------------
    def body_limit(self, ri):
        return self.ends[ri].body_bytes

    def form(self, ri, pi):
        d = self.ends[ri].descs[pi]
        return d is not None and d[0] == "form"

    def page(self, ri):
        return self.ends[ri].page

    def decode(self, ri: int, pi: int, text: str, lenient: bool):
        if self.form(ri, pi):
            from interpreter import web_adapter
            return web_adapter.decode(self.it, self.ends[ri].descs[pi], text)
        return jsonwire.from_json(self.ends[ri].descs[pi], text, self.it, lenient)

    def page_endpoint(self, ri):
        return self.page(ri)

    def granted(self, ri: int, who) -> bool:
        r = self.it.invoke_method(self.ends[ri].auth, "grantedTo", [(None, who)])
        return r is True

    def call(self, ri: int, args, rid: str, template: str) -> d.Body:
        e = self.ends[ri]
        vals = []
        for p, a in zip(self.routes[ri].params, args):
            if isinstance(a, d.Context) and p.name in e.queues:
                vals.append((None, self.queue_value(e.queues[p.name])))
            elif isinstance(a, d.Context):
                ctx = request_context(rid, template)
                vals.append((None, ctx if p.name and self._type_name(e, p.name) != "Logger" else ctx.fields["log"]))
            elif isinstance(a, d.Who):
                vals.append((None, a.identity))
            elif isinstance(a, d.Absent):
                vals.append((None, None))
            else:
                vals.append((None, a))
        hooked = [u for u in e.aspects if direct_tokens(u)[1].text in self.it.aspects]     # the kit's aspects have no hooks
        mark = len(self.it.held_guards)
        try:
            # every request's handler runs as a task of its own, `request`, with its own count of live activations,
            # never the count of the task that sent the request (LR 10.8; D-2036), as on the VM and natively. Its
            # scheduler is this thread's alone: `main` keeps the program's on its own thread, even beside a handler
            # still running after the shutdown deadline (D-1872)
            with task_of_its_own(self.it, "request") as sched:
                coerced = self._coerce(ri, e, vals) if e.coercions else None
                if self.it.is_async(e.head):
                    sched.request_started = time.monotonic_ns()
                    sched.request_deadline = getattr(rl.LOCAL, 'deadline', None)
                    sched.main.deadline = getattr(rl.LOCAL, 'deadline', None)
                    future = self.it.call(e.head, e.body, vals, self.state if e.method else None, hooked or None, coerced)
                    try:
                        r = self.it.await_value(future)
                    except CancelSignal:
                        self.it.sched.drain_detached(observe_cancel=False)
                        raise
                    # the tasks the handler detached run on the request's executor under the host supervisor, as
                    # natively: each completes or, past the request's deadline, is cancelled, and the supervisor
                    # writes its `task-completion` record before the request ends (Platform 4.1; X-1154, D-1834)
                    self.it.sched.drain_detached(observe_cancel=False)
                else:
                    r = self.it.call(e.head, e.body, vals, self.state if e.method else None, hooked or None, coerced)
        except CancelSignal:
            raise d.HandlerFailed("http.timeout") from None
        except (DefectSignal, RecursionError, FortisError) as stop:
            self.it.poison_guards(mark)                    # the stopped task never drops its guards (X-952)
            raise d.HandlerFailed(self.halted(stop)) from None
        if isinstance(r, Failure):
            if e.fallback is not None and not any(code == r.code for code, _ in self.routes[ri].failures):
                self.it.emit_report(r, "report")
                status = next((status for variant, status in self.routes[ri].responses if variant == e.fallback), 500)
                return d.Body(e.fallback, d.problem(status, r.code, rid).body, problem=True)
            raise d.HandlerFailed(r.code)
        try:
            return self._encoded(ri, e, r)
        except (DefectSignal, RecursionError, FortisError) as stop:
            # a result that does not encode stops the request's task as a defect would: 500, the reason on standard
            # error, and the host goes on, as the VM answers it (X-923 (8), Platform 2.3; D-1127)
            raise d.HandlerFailed(self.halted(stop)) from None

    def _encoded(self, ri: int, e, r) -> d.Body:
        """The response body of a handler's result `r`."""
        if isinstance(r, Instance) and r.cls is self.it.http_policy_classes.get("Download"):
            from interpreter import web                    # a file answer (Platform 4.2, Downloads; X-1408)
            return d.Body(None, None, download=(bytes(r.fields["bytes"].data), web.download_headers(r.fields["mediaType"], r.fields["name"])))
        if self.page(ri):
            from interpreter import web
            if r.cls is self.it.web_classes["Page"]:
                title = r.fields["title"]
                return d.Body(None, web.document(r.fields["body"], self.head.name.split("@", 1)[0] if title is None else title), True, r.fields["location"],
                              cookie=r.fields.get("cookie"))
            return d.Body(None, web.document(r.fields["content"], self.head.name.split("@", 1)[0]), True)
        if self.routes[ri].responses and isinstance(r, EnumValue):
            payload = list(r.payload.values())
            if not payload:
                return d.Body(r.variant, None)
            if len(payload) == 1:
                return d.Body(r.variant, jsonwire.to_json(payload[0]))
            return d.Body(r.variant, "{" + ",".join(f"{jsonwire.codec.json_string(k)}:{jsonwire.to_json(v)}" for k, v in r.payload.items()) + "}")
        # a handler that declares no result answers with no body, whether its call gives None or, for a `try` handler,
        # the void value (D-3034; D-3080 its duplicate; the VM's and native code's answer)
        if (r is None or r is VOID) and self._returns_void(e):
            return d.Body(None, None)
        return d.Body(None, jsonwire.to_json(r))

    @staticmethod
    def halted(stop) -> str:
        """A handler that stops on a defect or a dynamic check ends its request's task (LR 10.8, D-1039): the request
        is answered with a 500 problem under this code, the reason goes to standard error, as the VM writes it, and
        the host goes on serving."""
        if isinstance(stop, DefectSignal):
            why = f"defect: {stop.kind}"
        elif isinstance(stop, RecursionError):
            why = "defect: stack_exhaustion"
        else:
            why = f"dynamic: {stop}"
        output.write(sys.stderr, f"http: a handler stopped ({why})\n")
        return RUNTIME_DEFECT

    def _type_name(self, e: Endpoint, pname: str) -> str:
        for n, tnode in self._params(e.head):
            if n == pname:
                return next((t.text for t in tokens(tnode) if t.kind == "UPPER"), "")
        return ""

    @staticmethod
    def _returns_void(e: Endpoint) -> bool:
        sig = find(e.head, "funcSignature")
        return sig is None or not any(name(c) == "type" for c in children(sig))

    # ---- the jobs (Platform 5.5; X-1410) --------------------------------------------------------------------------
    def _queue_payload(self, tnode) -> str:
        """`Queue[T]`'s T, by the name the program keys it under."""
        names = [t.text for t in tokens(tnode) if t.kind == "UPPER"]
        n = names[1] if len(names) > 1 else ""
        return self.scope.get(n, n) if self.scope else n

    def _add_job(self, parts: List[str], scope: Dict[str, str]):
        from interpreter import jobs
        it = self.it
        parts = self._resolved(parts, scope)
        if len(parts) == 2 and parts[0] in it.classes:
            cls = it.classes[parts[0]]
            head, body = cls.methods[parts[1]][:2]
            aspects, method = self._method_aspects(cls, parts[1]), True
        elif len(parts) == 1 and parts[0] in it.funcs:
            head, body = it.funcs[parts[0]]
            aspects, method = it.func_aspects.get(parts[0], []), False
        else:
            raise ValueError(f"job `{'.'.join(parts)}` names no function the interpreter can find")
        use = next((u for u in aspects if direct_tokens(u)[1].text in ("job", "schedule")), None)
        if use is None:
            raise ValueError(f"`{'.'.join(parts)}` carries no aspect of the jobs kit")
        label = it.head_labels.get(id(head), ".".join(parts)).removeprefix("function ").removeprefix("method ")
        module = (it.head_module.get(id(head)) or "main").split("@", 1)[0]
        spec = jobs.Spec(f"{module}.{label.split('@', 1)[0]}", direct_tokens(use)[1].text)
        named = {k: e for k, e in use_args(use) if k}
        from interpreter.eval import Env
        env = Env(it.globals)
        env.module = it.head_module.get(id(head), env.module)
        value = lambda e: it.eval(e, env)
        ns = lambda e: (lambda v: None if v is None else v.ns)(value(e))
        if "retry" in named:
            from checker.http import limit_value
            fields = dict(limit_fields(limit_value(named["retry"], lambda key: None)))
            if "attempts" in fields:
                spec.attempts = int(value(fields["attempts"]))
            if "backoff" in fields:
                spec.backoff_ns = ns(fields["backoff"])
            if "maxBackoff" in fields:
                spec.max_backoff_ns = ns(fields["maxBackoff"])
        if "timeout" in named:
            spec.timeout_ns = ns(named["timeout"])
        if "concurrency" in named:
            spec.concurrency = int(value(named["concurrency"]))
        if "queue" in named:
            spec.queue = int(value(named["queue"]))
        if "every" in named:
            spec.every_ns = ns(named["every"])
        if "cron" in named:
            spec.cron = value(named["cron"])
        params, payload_desc = [], None
        for pname, tnode in self._params(head):
            tname = next((t.text for t in tokens(tnode) if t.kind == "UPPER"), "")
            if tname == "TaskContext":
                params.append((pname, "task", None))
            elif tname == "Queue":
                params.append((pname, "queue", self._queue_payload(tnode)))
            else:
                # a coerced payload is carried as its accepted type, the coercion's parameter type, which a queue of
                # that type enqueues; the run's call coerces it (LR 8.5; Platform 5.5; D-3081, as the VM and native code)
                coercion = it.coercion_of(head, pname)
                if coercion is not None:
                    tnode = self._accepted(coercion, tnode)
                    tname = next((t.text for t in tokens(tnode) if t.kind == "UPPER"), "")
                params.append((pname, "payload", None))
                payload_desc = it.type_desc(tnode)
                spec.payload = self.scope.get(tname, tname) if self.scope else tname
        self.job_ends.append(JobEnd(spec, head, body, method, aspects, params, payload_desc))

    def job_specs(self):
        return [j.spec for j in self.job_ends]

    def job_of(self, payload: str) -> int:
        return next(i for i, j in enumerate(self.job_ends) if getattr(j.spec, "payload", None) == payload)

    def queue_value(self, payload: str) -> Instance:
        q = Instance(QUEUE, {})
        q.host, q.job = self, self.job_of(payload)
        return q

    def enqueue(self, job: int, value) -> Optional[str]:
        """`Queue[T].enqueue(payload)`: the payload's canonical wire text into the job's queue at once (X-1410)."""
        if self.runner is None:
            from interpreter import jobs
            return jobs.STOPPING
        from interpreter import tracing
        code = self.runner.enqueue(job, jsonwire.to_json(value), tracing.capture())
        self.job_gauges()
        return code

    def job_gauges(self) -> None:
        if self.runner is None:
            return
        with getattr(self.runner, "lock", None) or self.runner.cond:
            counts = [(j.spec.name, self.runner.core.waiting_count(i), self.runner.core.running[i]) for i, j in enumerate(self.job_ends)]
        for name_, waiting, running in counts:
            self.it.metrics.job_gauges(name_, waiting, running)

    def run_job(self, run):
        """One attempt of a run (Platform 5.5): its arguments minted and decoded, the function called on the state as a
        route's handler is, in a task of its own; (the failure's code or None, whether it stopped on a defect)."""
        from interpreter import jobs
        j = self.job_ends[run.job]
        vals = []
        try:
            for pname, place, payload in j.params:
                if place == "payload":
                    vals.append((None, jsonwire.from_json(j.payload_desc, run.payload, self.it, False)))
                elif place == "task":
                    vals.append((None, task_context(run.id, j.spec.name, run.attempt)))
                else:
                    vals.append((None, self.queue_value(payload)))
        except jsonwire.Invalid:
            output.write(sys.stderr, f"jobs: the payload of {j.spec.name} did not decode\n")
            return jobs.DEFECT, True
        hooked = [u for u in j.aspects if direct_tokens(u)[1].text in self.it.aspects]
        mark = len(self.it.held_guards)
        deadline = time.monotonic_ns() + j.spec.timeout_ns if j.spec.timeout_ns is not None else None
        try:
            with rl.activate(deadline):
                with task_of_its_own(self.it, "job") as sched:
                    if self.it.is_async(j.head):
                        sched.request_started = time.monotonic_ns()
                        sched.request_deadline = deadline
                        sched.main.deadline = deadline
                        future = self.it.call(j.head, j.body, vals, self.state if j.method else None, hooked or None)
                        try:
                            r = self.it.await_value(future)
                        except CancelSignal:
                            self.it.sched.drain_detached(observe_cancel=False)
                            raise
                        self.it.sched.drain_detached(observe_cancel=False)
                    else:
                        r = self.it.call(j.head, j.body, vals, self.state if j.method else None, hooked or None)
        except CancelSignal:
            return jobs.TIMEOUT, False
        except (DefectSignal, RecursionError, FortisError) as stop:
            self.it.poison_guards(mark)
            if isinstance(stop, DefectSignal):
                why = f"defect: {stop.kind}"
            elif isinstance(stop, RecursionError):
                why = "defect: stack_exhaustion"
            else:
                why = f"dynamic: {stop}"
            output.write(sys.stderr, f"jobs: a run of {j.spec.name} stopped ({why})\n")
            return jobs.DEFECT, True
        # a run that fails keeps its own failure, a mail session's `mail.timeout` at the run's deadline included; only one
        # that succeeds past its `timeout:` is `job.timeout`, as fortis_runtime::jobs judges it (D-2908)
        if isinstance(r, Failure):
            return r.code, False
        if deadline is not None and time.monotonic_ns() >= deadline:
            return jobs.TIMEOUT, False
        return None, False

    def job_emit(self, rep):
        """A run's step reported: its `job` record, and its count in `/metrics`."""
        rec = records.job(rep.name, rep.trigger, rep.outcome, rep.run, rep.attempt if rep.run is not None else None,
                          rep.duration_ns, rep.code, rep.retry_ns)
        self.it.emit(rec)
        self.it.metrics.job_ended(rep.name, rep.outcome, rep.duration_ns)
        self.job_gauges()
        return rep

    def begin_jobs(self, manual: bool, evaluate=None, workers: int = 4) -> None:
        """The server has started: a started one's jobs wait for its test's `runJobs()` and `advance(by:)`, in job time
        from the clock's `now()`; a served one's run on `workers` threads of their own, on the clock's time, each run
        under `evaluate` (the server's one evaluation at a time)."""
        if not self.job_ends:
            return
        from interpreter import jobs
        self.it.metrics.set_jobs([j.spec.name for j in self.job_ends])
        if manual:
            now = self.now().ns if self.clock is not None else time.time_ns()
            self.runner = jobs.Driver(jobs.Core(self.job_specs(), now), now)
            return
        def execute(run):
            with evaluate():
                return self.run_job(run)
        self.runner = jobs.Pool(jobs.Core(self.job_specs(), time.time_ns()), workers, execute, self.job_emit)
        self.runner.begin()

    def stop_jobs(self) -> None:
        """The host begins to stop: no occurrence or waiting run starts again; each job's waiting runs are dropped, one
        `warn` record per job with the count (`job.dropped`)."""
        if self.runner is None:
            return
        from interpreter import jobs
        for job, count in self.runner.stop():
            self.it.emit(records.job_log("warn", jobs.DROPPED_MESSAGE, "host", {"reason": jobs.DROPPED, "count": str(count)}, self.job_ends[job].spec.name, None))
        self.job_gauges()

    def jobs_still_running(self, timeout_s: float):
        """After `stop_jobs`: the runs still running once they end or `timeout_s` passes, each reported."""
        from interpreter import jobs
        if self.runner is None:
            return []
        left = self.runner.wait_idle(timeout_s) if isinstance(self.runner, jobs.Pool) else self.runner.in_flight()
        for run in left:
            self.it.emit(records.job_log("error", jobs.STILL_RUNNING, "host", {}, self.job_ends[run.job].spec.name, run.id))
        return left

    def drive(self, by_ns: Optional[int]):
        """A test's `runJobs()` (`by_ns` None) or `advance(by:)`: what ran, in order; the failure's code past
        `jobs.MAX_RUNS`."""
        from interpreter import jobs
        if not isinstance(self.runner, jobs.Driver):
            return []
        try:
            if by_ns is None:
                return self.runner.run_jobs(self.run_job, self.job_emit)
            return self.runner.advance(by_ns, self.run_job, self.job_emit)
        except jobs.Unfinished:
            return jobs.UNFINISHED

    def ready(self) -> bool:
        if isinstance(self.state, Instance) and "fortisDatabaseReadiness" in self.state.cls.methods:
            head,body = self.state.cls.methods["fortisDatabaseReadiness"][:2]
            if self.it.call(head,body,[],self.state,None) is not True: return False
        for ref in self.head.readiness:
            parts = self._resolved(ref.parts, self.scope)
            if len(parts) == 2 and parts[0] in self.it.classes:
                head, body = self.it.classes[parts[0]].methods[parts[1]][:2]
                r = self.it.call(head, body, [], self.state, None)
            else:
                head, body = self.it.funcs[parts[0]]
                r = self.it.call(head, body, [], None, None)
            if r is not True:
                return False
        return True

    def now_ns(self) -> int:
        return time.monotonic_ns()

    def prepare(self, req, rid, identity=None):
        from interpreter import request_limits as rl
        if rl.remaining_ns() == 0: return None
        self.session_error = False
        sessions.LOCAL.request = None
        config = self.authenticator_value.fields.get("session") if isinstance(self.authenticator_value, Instance) else None
        if config is not None:
            try: sessions.LOCAL.request = sessions.Request(config, req.headers, self.now().ns // 1_000_000_000)
            except data.DataError:
                self.session_error = True
                self.it.emit(records.request_log('error', 'session storage failed', 'http', {}, rid, d.label(self.routes, req.method, req.target)))
                sessions.LOCAL.request = sessions.Request(config, req.headers, self.now().ns // 1_000_000_000, load=False)
        routing_method = d.request_method(self.routes, req.method, req.target, self)
        if not self.session_error and identity is None and self.authenticator_value is not None and d.needs_caller(self.routes, routing_method, req.target):
            identity = self.authenticate(req.headers, rid, d.label(self.routes, routing_method, req.target), req)
        return identity

    def dispatch(self, method: str, target: str, body: str = "", headers=(), identity=None, fresh_id: Optional[str] = None, started_ns: Optional[int] = None, secure: bool = False, client: str = "", protocol: str = "1.1") -> d.Dispatched:
        from interpreter import tracing
        rid = fresh_id or secrets.token_hex(16)
        req = d.Request(method, target, list(headers), body, started_ns, secure, client)
        route = d.label(self.routes, d.request_method(self.routes, method, target, self), target)
        with tracing.activate(None):
            span = tracing.server_span(method, route, secure, headers)
            if span is not None: span.attrs["network.protocol.version"] = protocol
            try:
                identity = self.prepare(req, d.request_id(req.headers, rid), identity)
                out = d.dispatch(self.host, req, identity, rid, self)
                if span is not None:
                    span.attrs['http.response.status_code'] = out.response.status
                    if out.response.status >= 500: span.error(out.failure or 'http.internal_error')
                if out.log is not None:
                    self.it.emit(out.log)
                self.it.emit(out.record)
                return out
            finally:
                tracing.finish(span)

    # ---- authentication (R19; X-929) ---------------------------------------------------------------------------------
    def credentials(self, headers) -> Instance:
        """The request's `Credentials`, by the dispatcher's rule (`credential_headers`, shared with dispatch.rs)."""
        from interpreter.intrinsics import MapVal, freeze
        entries = MapVal()
        for k, v in d.credential_headers(headers):
            entries.entries[freeze(k)] = (k, v)
        return Instance(self.it.classes["Credentials"], {"headers": entries})

    def now(self):
        """The time a token's `exp` and `nbf` are checked against: the clock `run` was given, else the system's."""
        from interpreter.intrinsics import TimestampVal
        if self.clock is not None:
            return self.it.invoke_method(self.clock, "now", [])
        return TimestampVal(time.time_ns())

    def authenticate(self, headers, rid: str, route: str, req=None):
        """The caller the authenticator gives for a request's credentials, or None: the dispatcher then answers 401 with
        `WWW-Authenticate: Bearer` and no reason (X-921). The reason, the failure's code alone, is logged with the
        request's ID and route; no key, token or claim reaches the record (X-887). The authenticator's host companion,
        `authenticateScoped`, also gives the scopes the credential holds, which go on `req` for `scopes:`; an issuer's
        key set that cannot be had (`auth.keys_unavailable`) marks `req` for a 503 and is an `error` record
        (X-1417)."""
        request = sessions.current()
        if request is not None:
            if request.caller is None:
                self.it.emit(records.request_log("warn", "authentication refused", "host", {"reason": "auth.missing"}, rid, route))
                return None
            caller_name = self.head.caller.parts[-1] if self.head.caller else "Anonymous"
            cls = self.it.classes.get(self.scope.get(caller_name, caller_name))
            if cls is None: return None
            desc = ("class", cls, {f: self.it.type_desc(t) for f, t in cls.field_types.items()})
            try: return jsonwire.from_json(desc, request.caller, self.it, False)
            except jsonwire.Invalid:
                self.it.emit(records.request_log("warn", "authentication refused", "host", {"reason": "auth.malformed"}, rid, route))
                return None
        got = self.it.invoke_method(self.authenticator_value, "authenticateScoped", [(None, self.credentials(headers)), (None, self.now())])
        if isinstance(got, Failure):
            if got.code == KEYS_UNAVAILABLE:
                if req is not None:
                    req.unavailable = True
                self.it.emit(records.request_log("error", "authentication unavailable", "host", {"reason": got.code}, rid, route))
                return None
            self.it.emit(records.request_log("warn", "authentication refused", "host", {"reason": got.code}, rid, route))
            return None
        if req is not None:
            req.scopes = list(got.fields["scopes"].items)
        return got.fields["caller"]
