"""The HTTP kit's request dispatcher (Platform 4.1, 4.2, 4.5; v0.3 R5, R10, R11, R20; X-920 to X-922), the peer of
`fortis-runtime/src/dispatch.rs`, step for step: a function from a request to a response. It normalises the path,
matches the route table the application head lists (404 and 405 problems), answers `/health`, `/ready` and
`/metrics`, runs the `auth:` step (401 and 403), binds the path, the query string and the body to the handler's
parameters (422 for a value that does not decode), calls the handler, maps its failure through `failures:` (500 for
any other; a coerced parameter's coercion that fails: 422, naming the parameter) and encodes the result. It keeps the request ID, feeds the metric registry and gives the access record.
The interpreter's adapter (`interpreter/http_host.py`) supplies the values; `tests/cases/http/dispatch.json` drives
both languages."""
from __future__ import annotations

import threading
from dataclasses import dataclass, field
from typing import Any, Dict, List, Optional, Tuple

from interpreter import jsonwire, numeric, records, web, request_limits as rl

UNMATCHED = "unmatched"
JSON = "application/json"
PROBLEM = "application/problem+json"
METRICS = "text/plain; version=0.0.4"


@dataclass
class Param:
    name: str
    place: str                  # context | who | path | query | body
    scalar: str = "json"        # int | bool | text | json: the JSON form of a path or query text
    optional: bool = False
    whole: bool = False
    lenient: bool = False


@dataclass
class Route:
    method: str
    template: str
    segments: List[Tuple[str, Any]]     # ("literal", text) | ("param", (name, domain))
    kind: str = "handler"               # handler | health | ready | metrics
    params: List[Param] = field(default_factory=list)
    status: int = 200
    responses: List[Tuple[str, int]] = field(default_factory=list)
    failures: List[Tuple[str, int]] = field(default_factory=list)
    auth: bool = False
    limits: rl.Limits = field(default_factory=rl.Limits)
    page: bool = False
    upload: bool = False                # binds an upload form: its body is bytes (Platform 4.2, Uploads; X-1408)
    scopes: List[str] = field(default_factory=list)     # `scopes:`, those the credential must all hold (X-1417)


@dataclass
class Request:
    method: str
    target: str
    headers: List[Tuple[str, str]] = field(default_factory=list)
    body: str = ""                      # bytes on an upload route (X-1408)
    # when the host had the request whole: its clock starts there, not at the baton it may wait for (D-1126)
    started_ns: Optional[int] = None
    secure: bool = False
    client: str = ""
    prechecked: bool = False
    managed_metrics: bool = False
    # what the host's authentication step found besides the caller (X-1417): the scopes the credential holds, and
    # whether an issuer's key set could not be had, which answers 503
    scopes: List[str] = field(default_factory=list)
    unavailable: bool = False
    handler_started: bool = False


@dataclass
class Response:
    status: int
    headers: List[Tuple[str, str]]
    body: str


@dataclass
class Host:
    routes: List[Route]
    metrics: Any                       # interpreter.metrics.Registry
    phase: str = "serving"             # starting | serving | stopping
    authenticator: bool = False
    limits: rl.Limits = field(default_factory=rl.Limits)
    buckets: dict = field(default_factory=dict)


@dataclass
class Dispatched:
    response: Response
    route: str
    failure: Optional[str]
    access: Tuple[str, str]
    record: Any = None          # the access record itself, for the interpreter's diagnostic plane
    log: Any = None             # a refusal's request `log` record, written before the access record (X-1417)


class Context:
    """A server-context argument the backend mints (`RequestContext`, its `Logger`)."""


class Absent:
    """An optional parameter the request leaves out."""


@dataclass
class Who:
    identity: Any


@dataclass
class Body:
    variant: Optional[str]
    json: Optional[str]
    html: bool = False
    location: Optional[str] = None
    problem: bool = False
    download: Optional[Tuple[bytes, list]] = None      # a `Download`: its content and headers (Platform 4.2; X-1408)
    cookie: Optional[str] = None        # a sign-in's binding cookie, set beside its redirect (Platform 8.4; X-1418)


class HandlerFailed(Exception):
    """A handler call that gave no body: its failure's code and, for the failure of a coerced parameter's coercion,
    that parameter (LR 8.5, Platform 4.1; X-1413), which `handle` answers as a binding failure."""
    def __init__(self, code: str, parameter: Optional[str] = None):
        super().__init__(code)
        self.code = code
        self.parameter = parameter


def request_id(headers: List[Tuple[str, str]], fresh: str) -> str:
    """A request ID kept from the request: 1 to 64 visible ASCII characters (X-887)."""
    for k, v in headers:
        if k.lower() == "x-request-id":
            if v and len(v) <= 64 and all(0x21 <= ord(c) <= 0x7E for c in v):
                return v
            break
    return fresh


def credential_headers(headers: List[Tuple[str, str]]) -> List[Tuple[str, str]]:
    """The headers a request's `Credentials` hold (`fortis.security`, R19; X-929), which the host gives the
    authenticator before it calls `dispatch` with the caller: each name in ASCII lower case, in first-seen order, and a
    name sent more than once with its values joined by ", " (RFC 9110 5.3), so that no key or token matches it."""
    out: Dict[str, str] = {}
    for k, v in headers:
        k = "".join(chr(ord(c) + 32) if "A" <= c <= "Z" else c for c in k)
        out[k] = out[k] + ", " + v if k in out else v
    return list(out.items())


def needs_caller(routes: List[Route], method: str, target: str) -> bool:
    """Whether a request matches a route with `auth:` or `scopes:`, so that the host asks its authenticator for the
    caller (R19; X-929, X-1417): only then, so a public endpoint never logs a refused credential."""
    segs = normalise(target.split("#", 1)[0].partition("?")[0] or "/")
    if segs is None:
        return False
    found, _ = route_for(routes, method, segs, "")
    return found is not None and (found[1].auth or bool(found[1].scopes))


AUTHORISATION_REFUSED = "authorisation refused"

# the request a handler runs for, and its host: what `fortis.security.openid`'s `begin` and `complete` read (its
# cookies, its query, its path, the application's clock), which no handler parameter carries (X-1418)
CURRENT = threading.local()


def insufficient_scope(route: Route, rid: str) -> Answer:
    """The 403 of a credential without every scope the endpoint's `scopes:` lists (RFC 6750 3.1; X-1417): its
    `WWW-Authenticate` names the endpoint's scopes in their written order, and its record names them too, never the
    credential's."""
    listed = " ".join(route.scopes)
    a = problem(403, "http.forbidden", rid)
    a.extra.append(("WWW-Authenticate", f'Bearer error="insufficient_scope", scope="{listed}"'))
    a.log = records.request_log("warn", AUTHORISATION_REFUSED, "host", {"scopes": listed}, rid, route.template)
    return a


def percent_decode(s: str) -> Optional[str]:
    """`%XX` only (RFC 3986); the text must be UTF-8 afterwards."""
    out = bytearray()
    raw = s.encode("utf-8")
    i = 0
    while i < len(raw):
        if raw[i] == 0x25:
            pair = raw[i + 1:i + 3]
            if len(pair) != 2 or any(c not in b"0123456789abcdefABCDEF" for c in pair):
                return None
            out.append(int(pair.decode("ascii"), 16))
            i += 3
        else:
            out.append(raw[i])
            i += 1
    try:
        return out.decode("utf-8")
    except UnicodeDecodeError:
        return None


def nfc(text: str) -> str:
    """Unicode 15.1's NFC from the shared tables (LR 6.6), whose module loads only for text that is not ASCII."""
    if text.isascii():
        return text
    from interpreter.unicode_text import nfc as composed
    return composed(text)


def normalise(path: str) -> Optional[List[str]]:
    """Platform 4.1: split on `/` first, then percent-decode each segment, then refuse one that is empty, `.`, `..` or
    holds a decoded `/`, then NFC (D-1075). `/` alone has no segments."""
    if not path.startswith("/"):
        return None
    if path == "/":
        return []
    out = []
    for raw in path[1:].split("/"):
        seg = percent_decode(raw)
        if seg is None or seg in ("", ".", "..") or "/" in seg:
            return None
        out.append(nfc(seg))
    return out


def literal_matches(literal: str, seg: str) -> bool:
    """A template's literal segment against a normalised request segment, compared in NFC too (D-1075)."""
    return literal == seg or (not literal.isascii() and nfc(literal) == seg)


def query_pairs(q: str) -> Optional[List[Tuple[str, str]]]:
    out = []
    for part in q.split("&"):
        if not part:
            continue
        k, _, v = part.partition("=")
        dk, dv = percent_decode(k), percent_decode(v)
        if dk is None or dv is None:
            return None
        out.append((dk, dv))
    return out


def int_value(s: str) -> Optional[int]:
    """A path segment's or query value's canonical integer, a signed 128-bit value as fortis-runtime's `int_value`
    reads it, else None: a longer one never reaches Python's limit on integer text (D-2132)."""
    body = s[1:] if s.startswith("-") else s
    if not body or not (body.isascii() and body.isdigit()) or (len(body) > 1 and body[0] == "0") or s == "-0":
        return None
    return numeric.parse_i128(s)


def within(v: int, lo, hi) -> bool:
    return (lo is None or v >= lo) and (hi is None or v <= hi)


def matches(domain: dict, seg: str) -> bool:
    if "int" in domain:
        v = int_value(seg)
        return v is not None and within(v, *domain["int"])
    if "bool" in domain:
        return seg in ("true", "false")
    if "enum" in domain:
        return seg in domain["enum"]
    return within(len(seg), *domain["string"])


def scalar_json(scalar: str, text: str) -> Optional[str]:
    if scalar == "int":
        v = int_value(text)
        return None if v is None else jsonwire.int_text(v)
    if scalar == "bool":
        return text if text in ("true", "false") else None
    if scalar == "text":
        return jsonwire.codec.json_string(text)
    return None if scalar == "never" else text


@dataclass
class Answer:
    status: int
    content: Optional[str]
    body: str
    extra: List[Tuple[str, str]] = field(default_factory=list)
    failure: Optional[str] = None
    log: Any = None             # a refusal's request `log` record, written before the access record (X-1417)


def problem(status: int, code: str, rid: str, parameter: Optional[str] = None) -> Answer:
    return Answer(status, PROBLEM, jsonwire.problem(status, code, rid, parameter), [], code)


def fits(r: Route, segs: List[str]) -> bool:
    """Does the route's template match a path's segments?"""
    return len(r.segments) == len(segs) and all(
        literal_matches(v, seg) if k == "literal" else matches(v[1], seg) for (k, v), seg in zip(r.segments, segs))


def path_matches(routes: List[Route], segs: List[str]) -> bool:
    """Does some route's template match the path, whatever the route's method? Files answer only a path none matches
    (X-1366)."""
    return any(fits(r, segs) for r in routes)


def route_for(routes: List[Route], method: str, segs: List[str], rid: str):
    allowed: List[str] = []
    for i, r in enumerate(routes):
        if fits(r, segs):
            if r.method == method:
                return (i, r), None
            if r.method not in allowed:
                allowed.append(r.method)
    if not allowed:
        return None, problem(404, "http.not_found", rid)
    a = problem(405, "http.method_not_allowed", rid)
    a.extra.append(("Allow", ", ".join(sorted(allowed))))
    return None, a


def preflight(host, index, route, req, identity, rid, h):
    from . import sessions
    if route.kind != "handler": return None
    if rl.remaining_ns() == 0: return limit_answer(route, 503, 'http.timeout', rid)
    if getattr(h, "session_error", False):
        return sessions.page(500, "http.internal_error")
    # authenticate and authorise before anything of the request is read (X-921): an issuer's keys that cannot be
    # had, then no caller, then `scopes:`, then the `auth:` rule (X-1417)
    if route.auth or route.scopes:
        if req.unavailable:
            return problem(503, "auth.keys_unavailable", rid)
        if identity is None or not host.authenticator:
            if sessions.current() is not None and h.page_endpoint(index): return sessions.auth_answer(req, 401)
            a = problem(401, "http.unauthorized", rid)
            a.extra.append(("WWW-Authenticate", "Bearer"))
            return a
        if route.scopes and not all(s in req.scopes for s in route.scopes):
            return insufficient_scope(route, rid)
    if route.auth:
        if not h.granted(index, identity):
            if sessions.current() is not None and h.page_endpoint(index): return sessions.auth_answer(req, 403)
            return problem(403, "http.forbidden", rid)
    _, rates = rl.effective(route.limits, host.limits)
    if rates:
        from interpreter.codec import to_text
        key = "identity:" + to_text(identity) if route.auth or route.scopes else "address:" + rl.address_key(req.client)
        bucket = host.buckets.setdefault(index, rl.Buckets())
        retry = bucket.take(key, rates, h.now_ns())
        if retry:
            a = limit_answer(route, 429, "http.rate_limited", rid)
            a.extra.append(("Retry-After", str(retry)))
            return a
    session = sessions.current()
    if session is not None and not session.check(req.method, req.headers, '', req.secure, head_only=True):
        return sessions.page(403, "http.forbidden")
    return None


def limit_answer(route, status, code, rid):
    if route.page:
        return Answer(status, web.HTML, web.error_document(status, code), list(web.HEADERS) + [("Cache-Control", "no-store")], code)
    return problem(status, code, rid)


def handle(host: Host, index: int, route: Route, req: Request, segs: List[str], query: str, identity, rid: str, h) -> Answer:
    if route.kind == "health":
        return Answer(200, JSON, '"ok"')
    if route.kind == "ready":
        if host.phase == "serving" and h.ready():
            return Answer(200, JSON, '"ready"')
        return problem(503, "http.not_ready", rid)
    if route.kind == "metrics":
        # readiness first, as `/ready` evaluates it, so its operations count in this scrape (X-1412)
        from interpreter.metrics import gauges
        ready = host.phase == "serving" and h.ready()
        return Answer(200, METRICS, host.metrics.exposition() + gauges(ready, host.metrics.started_ns))
    from . import sessions
    if not req.prechecked:
        refused = preflight(host, index, route, req, identity, rid, h)
        if refused is not None: return refused
    who = identity if route.auth or route.scopes else None
    if sessions.current() is not None and not sessions.current().check(req.method, req.headers, req.body, req.secure):
        return sessions.page(403, "http.forbidden")
    # X-1022: bound every consumed body before request binding, including JSON without parameters.
    effective, _ = rl.effective(route.limits, host.limits)
    limit = effective.body_bytes
    if limit is None: limit = getattr(h, 'body_limit', lambda *_: None)(index)
    size = len(req.body) if isinstance(req.body, bytes) else len(req.body.encode('utf-8'))
    if route.method in ("POST", "PUT", "PATCH") and limit is not None and size > limit:
        return problem(413, 'http.too_large', rid)
    pairs = query_pairs(query)
    if pairs is None:
        return problem(400, "http.bad_query", rid)
    query_names = [p.name for p in route.params if p.place == "query"]
    seen: List[str] = []
    for k, _ in pairs:
        if k not in query_names:
            if req.method in ("GET", "HEAD") and getattr(h, "page", lambda *_: False)(index):
                continue
            return problem(422, "codec.unknown_field", rid, k)
        if k in seen:
            return problem(422, "codec.invalid", rid, k)
        seen.append(k)
    body_params = [(p.name, p.optional, p.whole) for p in route.params if p.place == "body"]
    form = next((p for pi, p in enumerate(route.params) if getattr(h, 'form', lambda *_: False)(index, pi)), None)
    if form is not None and route.upload:
        # an upload form binds a multipart body, kept as bytes (Platform 4.2, Uploads; X-1408)
        from interpreter import multipart
        boundary, refused = web.multipart_form(req.headers)
        if refused is not None:
            return problem(refused[0], refused[1], rid)
        parts = multipart.parse(req.body if isinstance(req.body, bytes) else req.body.encode('utf-8'), boundary)
        if parts is None:
            return problem(400, 'http.bad_body', rid)
        bodies = {form.name: (parts, effective.file_bytes)}
    elif form is not None:
        if not web.media_type(req.headers):
            return problem(415, 'http.unsupported_media_type', rid)
        try:
            web.pairs(req.body)
        except ValueError:
            return problem(400, 'http.bad_body', rid)
        bodies = {form.name: req.body}
    elif not body_params and route.method not in ("POST", "PUT", "PATCH"):
        bodies = {}
    elif not body_params and web.media_type(req.headers):
        # X-1018: a form with no fields, or only its CSRF field, to an endpoint that binds no body
        try:
            fields = web.pairs(req.body)
        except ValueError:
            return problem(422, 'codec.invalid', rid)
        if fields and (len(fields) != 1 or fields[0][0] != '_csrf'):
            return problem(422, 'codec.invalid', rid)
        bodies = {}
    else:
        try:
            bodies = jsonwire.bind_body(req.body, body_params)
        except jsonwire.Invalid as e:
            # an unknown member is named; a missing one or a body that is no object names nothing more
            return problem(422, e.code, rid, e.detail if e.code == "codec.unknown_field" else None)
    args: List[Any] = []
    for pi, p in enumerate(route.params):
        if p.place == "context":
            args.append(Context())
            continue
        if p.place == "who":
            if who is None:
                return problem(401, "http.unauthorized", rid)
            args.append(Who(who))
            who = None
            continue
        text = None
        if p.place == "path":
            at = next((i for i, (k, v) in enumerate(route.segments) if k == "param" and v[0] == p.name), None)
            text = scalar_json(p.scalar, segs[at]) if at is not None else None
            if text is None:
                return problem(422, "codec.invalid", rid, p.name)
        elif p.place == "query":
            got = next((v for k, v in pairs if k == p.name), None)
            if got is not None:
                text = scalar_json(p.scalar, got)
                if text is None:
                    return problem(422, "codec.invalid", rid, p.name)
        else:
            text = bodies.get(p.name)
        if text is None:
            if p.optional:
                args.append(Absent())
                continue
            return problem(422, "codec.invalid", rid, p.name)
        if p.scalar == "never":                      # an authority, which no request supplies (LR 11.6; D-2346)
            return problem(422, "codec.invalid", rid, p.name)
        try:
            args.append(h.decode(index, pi, text, p.lenient))
        except jsonwire.Invalid as e:
            return problem(422, e.code, rid, p.name)
    try:
        req.handler_started = True
        CURRENT.request, CURRENT.host = req, h
        body = h.call(index, args, rid, route.template)
    except HandlerFailed as f:
        if f.parameter is not None:
            # a coerced parameter's coercion failed: a binding failure, before the handler ran (LR 8.5; Platform 4.1)
            status = next((s for c, s in route.failures if c == f.code), 422)
            if getattr(h, 'page', lambda *_: False)(index):
                return Answer(status, web.HTML, web.error_document(status, f.code), list(web.HEADERS), f.code)
            return problem(status, f.code, rid, f.parameter)
        status = next((s for c, s in route.failures if c == f.code), 500)
        if getattr(h, 'page', lambda *_: False)(index):
            code = f.code if any(c == f.code for c, _ in route.failures) else 'http.internal_error'
            return Answer(status, web.HTML, web.error_document(status, code), list(web.HEADERS), f.code)
        return problem(status, f.code, rid)
    finally:
        CURRENT.request = CURRENT.host = None
    if body.location is not None:
        extra = [('Location', body.location)]
        if body.cookie is not None:             # the kit's redirect to an issuer (Platform 8.4; X-1418)
            # its binding cookie, unless the browser keeps the one it has, and never cached (Platform 4.2; D-2878)
            extra += ([('Set-Cookie', body.cookie)] if body.cookie else []) + [('Cache-Control', 'no-store')]
        return Answer(303, None, '', extra)
    if body.download is not None:
        data, headers = body.download
        return Answer(route.status, headers[0][1], data, headers[1:])
    status = route.status
    if body.variant is not None:
        status = next((s for v, s in route.responses if v == body.variant), route.status)
    if body.json is None:
        return Answer(status, None, "")
    return Answer(status, web.HTML if body.html else "application/problem+json" if body.problem else JSON, body.json, list(web.HEADERS) if body.html else [])


def label(routes: List[Route], method: str, target: str) -> str:
    """The label a request is counted and recorded under, as `dispatch` finds it: the template of the route that matches
    its method and path, or `unmatched`. The host names a request still running at the shutdown deadline by it (R3)."""
    path = target.split("#", 1)[0].partition("?")[0]
    segs = normalise(path or "/")
    if segs is None:
        return UNMATCHED
    found, _ = route_for(routes, method, segs, "")
    return found[1].template if found is not None else UNMATCHED


def request_method(routes, method, target, h):
    if method == "HEAD":
        segs = normalise(target.split("#", 1)[0].partition("?")[0] or "/")
        if segs is not None:
            explicit, _ = route_for(routes, "HEAD", segs, "")
            if explicit is not None: return "HEAD"
            found, _ = route_for(routes, "GET", segs, "")
            if found is not None and h.page_endpoint(found[0]): return "GET"
    return method


def dispatch(host: Host, req: Request, identity, fresh_id: str, h) -> Dispatched:
    """Answer one request. `identity` is the caller the host's authenticator verified, None when the request has no
    credential it accepts; `fresh_id` is the request ID the host drew, used when the request brings none it keeps."""
    rid = request_id(req.headers, fresh_id)
    started = req.started_ns if req.started_ns is not None else h.now_ns()
    target = req.target.split("#", 1)[0]
    path, _, query = target.partition("?")
    from . import sessions
    label = UNMATCHED
    segs = normalise(path or "/")
    if segs is None:
        answer = problem(400, "http.bad_path", rid)
    else:
        found, answer = route_for(host.routes, request_method(host.routes, req.method, req.target, h), segs, rid)
        if found is not None:
            i, r = found
            label = r.template
            if not req.managed_metrics: host.metrics.request_started(label)
            answer = handle(host, i, r, req, segs, query, identity, rid, h)
    if label == UNMATCHED and getattr(h, "session_error", False): answer = sessions.page(500, "http.internal_error")
    sessions.finish(answer)
    duration = h.now_ns() - started
    if label == UNMATCHED and not req.managed_metrics:
        host.metrics.request_started(label)
    if not req.managed_metrics: host.metrics.request_finished(req.method, label, answer.status, duration, answer.failure)
    record = records.access(rid, req.method, label, answer.status, duration, answer.failure)
    access = records.lines(record)
    headers = []
    if answer.content is not None:
        headers.append(("Content-Type", answer.content))
    headers.extend(answer.extra)
    headers.append(("X-Request-Id", rid))
    return Dispatched(Response(answer.status, headers, answer.body), label, answer.failure, access, record, answer.log)
