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
from interpreter.values import ClassInfo, EnumValue, Failure, FortisError, Instance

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


def logger_record(it, logger: Instance, level: str, args) -> None:
    """`request.log.info(message, field: value, ...)`: a `log` record carrying the request's ID and route (R11)."""
    from interpreter.values import display
    message = display(args[0][1]) if args else ""
    fields = {n: records.field_text(jsonwire.codec.to_text(v)) for n, v in args[1:]}
    where = it.stack[-1] if it.stack else "main"
    it.emit(records.request_log(level, message, where, fields, logger.fields["request"], logger.fields["route"]))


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


def head_module(it, state=None):
    """The tree of the module whose `application` head the host serves: the running module's own, else, in a package,
    the module whose head names the type of `state` (the value `run` or `start` was given). A test in another module
    of the package, such as one under `tests/`, starts the application the entry module declares (R13; D-1057)."""
    if heads.heads_of_tree(it.module) or getattr(it, "link", None) is None:
        return it.module
    declaring = [m for m in it.link.modules.values() if heads.heads_of_tree(m.tree)]
    held = state.cls.name if isinstance(state, Instance) else getattr(state, "enum", None)
    for m in declaring:
        head = heads.heads_of_tree(m.tree)[0][0]
        if head.state is not None and held is not None and it.link.key(m.key, head.state.parts[-1]) == held:
            return m.tree
    return declaring[0].tree if declaring else it.module


def holds_authority(desc) -> bool:
    """Whether a value of the type that this codec descriptor describes is, or holds at any depth, an authority, which is made
    from no request (LR 11.6; D-2346): the checker's `contains_authority`, over the descriptor."""
    if isinstance(desc, (tuple, list)):
        return any(holds_authority(x) for x in desc)
    if isinstance(desc, dict):
        return any(holds_authority(x) for x in desc.values())
    return "Authority" in (getattr(desc, "implements", None) or ())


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
            tname = next((t.text for t in tokens(tnode) if t.kind == "UPPER"), "")
            if tname in ("RequestContext", "Logger"):
                e.descs.append(None)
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
            if holds_authority(desc):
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
        self.routes.append(d.Route(method, template, segments, "handler", params, status, responses, failures, e.auth is not None, getattr(e, "limits", rl.Limits()), e.page))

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
            if isinstance(a, d.Context):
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
                if self.it.is_async(e.head):
                    sched.request_started = time.monotonic_ns()
                    sched.request_deadline = getattr(rl.LOCAL, 'deadline', None)
                    sched.main.deadline = getattr(rl.LOCAL, 'deadline', None)
                    future = self.it.call(e.head, e.body, vals, self.state if e.method else None, hooked or None)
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
                    r = self.it.call(e.head, e.body, vals, self.state if e.method else None, hooked or None)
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
        if self.page(ri):
            from interpreter import web
            if r.cls is self.it.web_classes["Page"]:
                title = r.fields["title"]
                return d.Body(None, web.document(r.fields["body"], self.head.name.split("@", 1)[0] if title is None else title), True, r.fields["location"])
            return d.Body(None, web.document(r.fields["content"], self.head.name.split("@", 1)[0]), True)
        if self.routes[ri].responses and isinstance(r, EnumValue):
            payload = list(r.payload.values())
            if not payload:
                return d.Body(r.variant, None)
            if len(payload) == 1:
                return d.Body(r.variant, jsonwire.to_json(payload[0]))
            return d.Body(r.variant, "{" + ",".join(f"{jsonwire.codec.json_string(k)}:{jsonwire.to_json(v)}" for k, v in r.payload.items()) + "}")
        if r is None and self._returns_void(e):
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
            identity = self.authenticate(req.headers, rid, d.label(self.routes, routing_method, req.target))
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

    def authenticate(self, headers, rid: str, route: str):
        """The caller the authenticator gives for a request's credentials, or None: the dispatcher then answers 401 with
        `WWW-Authenticate: Bearer` and no reason (X-921). The reason, the failure's code alone, is logged with the
        request's ID and route; no key, token or claim reaches the record (X-887)."""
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
        got = self.it.invoke_method(self.authenticator_value, "authenticate", [(None, self.credentials(headers)), (None, self.now())])
        if isinstance(got, Failure):
            self.it.emit(records.request_log("warn", "authentication refused", "host", {"reason": got.code}, rid, route))
            return None
        return got
