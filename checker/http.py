"""The HTTP kit's validator (Platform 4.1, 4.5; v0.3 R5, R10, R20; X-900 to X-902).

The kit declares its aspects (`http` and the specialisations `get`, `post`, `put`, `patch`, `delete`) in
`fortis.http.server`; the generic aspect rules of LR 11.8 type each application. This module adds the kit's own rules,
which the generic rules cannot state: the route template and the binding of each handler parameter to one place
(`E-HTTP-003`, `E-HTTP-004`), the wire eligibility of the body and the request-bound parameters (`E-HTTP-002`), the
shape of `status:`, `responses:`, `failures:` and `auth:` with the identity parameter `who` (`E-TYP-150`, as any
argument that does not match its aspect), and the route group `Routes.of`, whose conflicts are `E-HTTP-001`.

The functions above `class Endpoint` take plain data, so the shared case tables (tests/cases/http/) drive them in
both languages; the Rust peer is `compiler/crates/fortis-types/src/http.rs`."""
from __future__ import annotations

import re

from contextlib import contextmanager
from dataclasses import dataclass
from typing import Dict, List, Optional, Tuple

from lexer import Token
from tree import children, direct_tokens, find, name, tokens, walk

from checker.types import Named, OptionalT, Refined, int_bounds

KIT = "fortis.http.server"
SECURITY = "fortis.security"
KIT_MODULES = (KIT, SECURITY)
SPECIALISATIONS = {"get": "GET", "post": "POST", "put": "PUT", "patch": "PATCH", "delete": "DELETE"}
QUERY_METHODS = ("GET", "DELETE")
LITERAL_FORBIDDEN = set("/?#%{}")


# ---- route templates (Platform 4.1) ---------------------------------------------------------------------------------
def parse_template(path: str) -> Tuple[List[Tuple[str, str]], Optional[str]]:
    """A route template's segments, `("literal", text)` or `("param", name)`, and the problem that makes it no
    template, or None. A template starts with `/`; `/` alone has no segments. A segment is not empty, `.` or `..`
    (the server's normalisation refuses those in a request, so no request could reach one); a literal holds none of
    `/ ? # % { }`; a parameter is `{name}` with a lower-case name, named once."""
    if not path.startswith("/"):
        return [], "a route template starts with `/`"
    if path == "/":
        return [], None
    out: List[Tuple[str, str]] = []
    seen = set()
    for seg in path[1:].split("/"):
        if seg in ("", ".", ".."):
            return [], f"the segment `{seg}` can never match a normalised request path"
        if seg.startswith("{") and seg.endswith("}"):
            pn = seg[1:-1]
            if not pn or not pn[0].islower() or not all(c.isalnum() or c == "_" for c in pn):
                return [], f"`{seg}` is not a parameter segment `{{name}}`"
            if pn in seen:
                return [], f"the template names `{pn}` twice"
            seen.add(pn)
            out.append(("param", pn))
        elif LITERAL_FORBIDDEN & set(seg):
            return [], f"the literal segment `{seg}` holds a character a decoded segment cannot (`/ ? # % {{ }}`)"
        else:
            out.append(("literal", seg))
    return out, None


def bind(method: str, template: List[Tuple[str, str]], params: List[Tuple[str, str]]) -> Tuple[Dict[str, str], List[Tuple[str, str, str]]]:
    """The one place each handler parameter is bound from (Platform 4.1): `context` for a server-context type, `path`
    when the template names it, then `query` for GET and DELETE and `body` otherwise. `params` is
    [(name, "context" | "request")]. Problems are (code, parameter, message)."""
    places: Dict[str, str] = {}
    problems: List[Tuple[str, str, str]] = []
    named = [n for kind, n in template if kind == "param"]
    kinds = dict(params)
    for n in named:
        if n not in kinds:
            problems.append(("E-HTTP-003", n, f"the template names `{{{n}}}`, but the handler has no parameter `{n}`"))
        elif kinds[n] == "context":
            problems.append(("E-HTTP-004", n, f"the template names `{{{n}}}`, a server-context parameter the request never supplies"))
    for n, kind in params:
        if kind == "context":
            places[n] = "context"
        elif n in named:
            places[n] = "path"
        else:
            places[n] = "query" if method in QUERY_METHODS else "body"
    return places, problems


# ---- the path-type domain and route conflicts (Platform 4.1, PLAT-04-09) ------------------------------------------
# A domain is {"int": [lo, hi]} (null for an open end), {"bool": true}, {"enum": [variant names]} or
# {"string": [lo, hi]} (scalar counts, null for an open end).
def int_text(seg: str) -> Optional[int]:
    body = seg[1:] if seg.startswith("-") else seg
    if not body or not body.isdigit() or (len(body) > 1 and body[0] == "0") or seg == "-0":
        return None
    return int(seg)


def within(v: int, lo, hi) -> bool:
    return (lo is None or v >= lo) and (hi is None or v <= hi)


def matches(domain: dict, seg: str) -> bool:
    """Does the literal segment parse as a value of the domain?"""
    if "int" in domain:
        v = int_text(seg)
        return v is not None and within(v, *domain["int"])
    if "bool" in domain:
        return seg in ("true", "false")
    if "enum" in domain:
        return seg in domain["enum"]
    return within(len(seg), *domain["string"])


def int_lengths(lo, hi) -> Tuple[int, Optional[int]]:
    """The fewest and most scalars in the canonical text of an integer in [lo, hi] (None: no most)."""
    if lo is None or hi is None:
        return 1, None
    if lo <= 0 <= hi:
        return 1, max(len(str(lo)), len(str(hi)))
    near = lo if lo > 0 else hi
    return len(str(near)), max(len(str(lo)), len(str(hi)))


def overlap(a: dict, b: dict) -> bool:
    """Is there one segment (at least one scalar) that parses as a value of both domains?"""
    if "string" in b and "string" not in a:
        a, b = b, a
    if "string" in a:
        lo, hi = a["string"]
        if "string" in b:
            n = max(1, lo or 1, b["string"][0] or 1)
            return within(n, None, hi) and within(n, None, b["string"][1])
        if "bool" in b:
            return any(within(len(t), lo, hi) for t in ("true", "false"))
        if "enum" in b:
            return any(within(len(v), lo, hi) for v in b["enum"])
        short, longest = int_lengths(*b["int"])
        return within(short, None, hi) and (longest is None or lo is None or longest >= lo)
    if "int" in a and "int" in b:
        los = [x for x in (a["int"][0], b["int"][0]) if x is not None]
        his = [x for x in (a["int"][1], b["int"][1]) if x is not None]
        return not los or not his or max(los) <= min(his)
    if "bool" in a and "bool" in b:
        return True
    if "enum" in a and "enum" in b:
        return bool(set(a["enum"]) & set(b["enum"]))
    return False


def nfc(text: str) -> str:
    """A literal segment as the server compares it: in NFC, from the shared Unicode 15.1 tables (Platform 4.1; LR 6.6)."""
    if text.isascii():
        return text
    from interpreter.unicode_text import nfc as composed
    return composed(text)


def conflict(a: dict, b: dict) -> bool:
    """Do two routes, {"method", "segments": [{"literal": text} | {"domain": domain}]}, match one request?"""
    if a["method"] != b["method"] or len(a["segments"]) != len(b["segments"]):
        return False
    for x, y in zip(a["segments"], b["segments"]):
        if "literal" in x and "literal" in y:
            if nfc(x["literal"]) != nfc(y["literal"]):
                return False
        elif "literal" in x or "literal" in y:
            lit, dom = (x["literal"], y["domain"]) if "literal" in x else (y["literal"], x["domain"])
            if not matches(dom, nfc(lit)):
                return False
        elif not overlap(x["domain"], y["domain"]):
            return False
    return True


# ---- the typer's side -----------------------------------------------------------------------------------------------
@dataclass
class Endpoint:
    label: str
    method: str
    path: str
    segments: List[dict]
    tok: object
    callers: list = None        # its parameters whose type implements `Identity`: (name, type), the caller (`who`)
    caller_decls: dict = None   # each caller's type declaration, resolved where the endpoint is declared (D-1133)


def literal_text(e) -> Optional[str]:
    ts = tokens(e) if e is not None else []
    if len(ts) == 1 and ts[0].kind == "STR" and "${" not in ts[0].text:
        return ts[0].text[1:-1]
    return None


def use_args(use) -> List[Tuple[Optional[str], object]]:
    al = find(use, "argList")
    out = []
    if al is None:
        return out
    for a in [c for c in children(al) if name(c) == "arg"]:
        ats = direct_tokens(a)
        if len(ats) > 1 and ats[1].text == ":":
            out.append((ats[0].text, find(a, "expr")))
        elif ats and ats[0].text == "...":
            continue
        else:
            out.append((None, find(a, "expr")))
    return out


def kit_application(typer, use):
    """(method, path expression, arguments, base declaration) when the aspect `use` applies resolves to the kit's
    `http`, by declaration: the name resolves to an aspect, and its specialisation chain ends at the `http` that
    `fortis.http.server` declares. None otherwise."""
    nm = direct_tokens(use)[1]
    d = typer.table.get(nm.text)
    method = None
    seen = set()
    while d is not None and d.kind == "aspect" and d.name not in seen:
        seen.add(d.name)
        a = d.aspect
        if a.get("base") is None:
            break
        bname, bal, _ = a["base"]
        for c in [c for c in children(bal) if name(c) == "arg"] if bal is not None else []:
            ats = direct_tokens(c)
            if len(ats) > 1 and ats[0].text == "method" and ats[1].text == ":":
                ets = tokens(find(c, "expr"))
                if len(ets) == 1:
                    method = ets[0].text
        d = a.get("base_decl") or typer.table.get(bname)
    if d is None or d.kind != "aspect" or d.name != "http" or d.module != KIT:
        return None
    args = use_args(use)
    path = next((e for lbl, e in args if lbl == "path"), None) or next((e for lbl, e in args if lbl is None), None)
    for lbl, e in args:
        if lbl == "method":
            ets = tokens(e)
            method = ets[-1].text if ets else method
    return method, path, args, d


def kit_type(typer, t, names) -> Optional[Named]:
    """The interface among `names`, declared by the kit or `fortis.security`, that the type's declaration implements
    directly (one of its `implements`), with its arguments."""
    d = typer.decl_of(t)
    if d is None:
        return None
    for i in d.implements:
        if i.name in names:
            idecl = typer.dc.resolve_type(i)
            if idecl is not None and (idecl.module in KIT_MODULES or (i.name == "Authority" and idecl.module.startswith("fortis"))):
                return i
    return None


def peel(t):
    while isinstance(t, OptionalT):
        t = t.inner
    return t


def is_context(typer, t) -> bool:
    """A server-context type (Platform 4.1, rule 1): it implements `ServerContext`, `Identity` or `Authority`, or is
    a `Shared` of one."""
    t = peel(t)
    if isinstance(t, Named) and t.name == "Shared" and t.args:
        t = t.args[0]
    return kit_type(typer, t, ("ServerContext", "Identity", "Authority")) is not None


def domain_of(typer, t) -> Optional[dict]:
    """The path-type domain of a parameter's type (Platform 4.1), or None outside it: integers and their refinements,
    `Bool`, enums without payloads, `String` with or without a scalar count, and newtypes over those."""
    for _ in range(8):
        bounds = int_bounds(t)
        if bounds is not None:
            return {"int": [bounds[0], bounds[1]]}
        if isinstance(t, Refined):
            if not t.base.package and t.base.name == "String" and t.kind == "scalars":
                return {"string": [t.lo, t.hi]}
            return None
        if not isinstance(t, Named):
            return None
        if not t.package and t.name == "Bool":
            return {"bool": True}
        if not t.package and t.name == "String":
            return {"string": [None, None]}
        d = typer.decl_of(t)
        if d is None:
            return None
        if d.kind == "enum" and d.variants and all(not p for p in d.variants.values()):
            return {"enum": sorted(d.variants)}
        if d.kind == "type" and d.alias is not None:
            t = d.alias
            continue
        return None
    return None


def http_rec(typer, code: str, msg: str, tok, endpoint: str, route: str, subject: str):
    rule = {"E-HTTP-001": "PLAT-04-09", "E-HTTP-002": "PLAT-04-10", "E-HTTP-003": "PLAT-04-09", "E-HTTP-004": "PLAT-04-08"}.get(code, "PLAT-04-01")
    typer.rec(code, msg, rule, tok, {"endpoint": endpoint, "route": route, "subject": subject})


def check_endpoint(typer, sig, label: str, use, nm, base, bound) -> None:
    """The kit's rules for one endpoint, after the generic aspect rules have bound its arguments (LR 11.8)."""
    app = kit_application(typer, use)
    if app is None:
        return
    method, path_e, args, _ = app
    path = literal_text(path_e)
    route = f"{method} {path}" if path is not None else f"{method} <path>"
    if path is None:
        typer.asp_err(f"@{nm.text}: the route template is a string literal (11.8)", tokens(path_e)[0] if path_e is not None else nm, "a string literal", "an expression", "path")
        return
    if "limits" in bound:
        check_limits(typer, bound["limits"][0], label, route)
    ptok = tokens(path_e)[0]
    segments, problem = parse_template(path)
    if problem is not None:
        http_rec(typer, "E-HTTP-003", f"{label}: `{path}` is not a route template: {problem} (Platform 4.1)", ptok, label, route, path)
        return
    has = {lbl for lbl, _ in args if lbl}
    # the caller: `who` is the one parameter whose type implements `Identity`; it is written only with `auth:`
    identities = [(pn, pt) for pn, pt, _ in sig.params if kit_type(typer, peel(pt), ("Identity",)) is not None]
    auth_e = next((e for lbl, e in args if lbl == "auth"), None)
    if auth_e is not None and [t.text for t in tokens(auth_e)] != ["null"]:
        rule_t = typer.infer(auth_e, _env())
        granted = kit_type(typer, rule_t, ("Authorisation",))
        if granted is None or len(granted.args) != 1:
            typer.asp_err(f"@{nm.text}: `auth:` names a value of {rule_t.show()}, which does not implement Authorisation[C] (Platform 4.1)", tokens(auth_e)[0], "a rule implementing Authorisation[C]", rule_t.show(), "auth")
        else:
            c = granted.args[0]
            whos = [(pn, pt) for pn, pt, _ in sig.params if typer.dc.same_type(peel(pt), c)]
            if not whos:
                typer.asp_err(f"@{nm.text}: `auth: {' '.join(t.text for t in tokens(auth_e))}` grants to {c.show()}, so {label} takes `who: {c.show()}`; it has none", nm, f"who: {c.show()}", "no such parameter", "who")
            elif len(whos) > 1:
                typer.asp_err(f"@{nm.text}: {label} takes {c.show()} twice ({' and '.join(w[0] for w in whos)}); the caller is one parameter", nm, f"one {c.show()} parameter", ", ".join(w[0] for w in whos), "who")
            for pn, pt in identities:
                if not typer.dc.same_type(peel(pt), c):
                    typer.asp_err(f"@{nm.text}: `{pn}: {pt.show()}` is a caller, but `auth:` grants to {c.show()}", nm, c.show(), pt.show(), pn)
    elif identities:
        pn, pt = identities[0]
        typer.asp_err(f"@{nm.text}: `{pn}: {pt.show()}` is the caller, which an endpoint takes only with `auth:` (Platform 4.1)", nm, "an `auth:` rule", "absent", pn)
    status_e = next((e for lbl, e in args if lbl == "status"), None)
    if status_e is not None:
        sts = tokens(status_e)
        bounds = int_bounds(typer.infer(status_e, _env()))
        if bounds is None or bounds[0] < 200 or bounds[1] > 299:
            typer.asp_err(f"@{nm.text}: a success status must be proved from 200 to 299 (Platform 4.1)", sts[0] if sts else nm, "200..299", " ".join(t.text for t in sts), "status")
    # results: the body type, or an envelope with `responses:`
    if "responses" in has and "status" in has:
        typer.asp_err(f"@{nm.text}: `status:` is the status of a body type; an envelope's statuses are its `responses:` map", nm, "status: or responses:", "both", "status")
    if "responses" not in has:
        ret = sig.ret
        if ret.show() not in ("Void", "<unknown>") and not page_result(typer, ret) and not typer.dc.implements(ret, "Encodable"):
            http_rec(typer, "E-HTTP-002", f"{label} returns {ret.show()}, which is not Encodable, so it cannot be a response body (Platform 4.5)", nm, label, route, ret.show())
    failures_e = next((e for lbl, e in args if lbl == "failures"), None)
    if failures_e is not None:
        check_failures(typer, failures_e, nm)
    responses_e = next((e for lbl, e in args if lbl == "responses"), None)
    if responses_e is not None:
        check_responses(typer, responses_e, nm)
    # binding: each parameter from one place
    kinds = [(pn, "context" if is_context(typer, pt) else "request") for pn, pt, _ in sig.params]
    places, problems = bind("GET" if method == "HEAD" and page_result(typer, sig.ret) else method, segments, kinds)
    for code, pn, msg in problems:
        http_rec(typer, code, f"{label}: {msg} (Platform 4.1)", ptok, label, route, pn)
    lenient_e = next((e for lbl, e in args if lbl == "lenient"), None)
    if lenient_e is not None:
        check_lenient(typer, lenient_e, nm, places)
    for pn, pt, _ in sig.params:
        place = places.get(pn)
        if check_form(typer, pt, place, method, sum(p == "body" for p in places.values()), nm, label, route, pn):
            continue
        if place == "path" and domain_of(typer, pt) is None:
            http_rec(typer, "E-HTTP-003", f"{label}: the path parameter `{pn}: {pt.show()}` is outside the path-type domain (integers, Bool, enums without payloads, String and newtypes over them; Platform 4.1)", ptok, label, route, pn)
        elif place in ("query", "body") and not typer.dc.implements(peel(pt), "Decodable"):
            http_rec(typer, "E-HTTP-002", f"{label}: the {place} parameter `{pn}: {pt.show()}` is not Decodable, so no request can supply it (Platform 4.5)", nm, label, route, pn)


def check_lenient(typer, e, nm, places) -> None:
    """`lenient: { note: true }`: each key a body- or query-bound parameter, each value `true` (Platform 4.5; X-920)."""
    ts = [t for t in tokens(e) if t.kind != "NL"]
    if not ts or ts[0].text != "{":
        typer.asp_err(f"@{nm.text}: `lenient:` is written `{{ parameter: true }}`", ts[0] if ts else nm, "{ parameter: true }", " ".join(t.text for t in ts), "lenient")
        return
    inner = ts[1:-1]
    i = 0
    while i < len(inner):
        if i + 2 >= len(inner) or inner[i + 1].text != ":":
            typer.asp_err(f"@{nm.text}: `lenient:` is written `{{ parameter: true }}`", inner[i], "parameter: true", inner[i].text, "lenient")
            return
        k, v = inner[i], inner[i + 2]
        if places.get(k.text) not in ("body", "query"):
            typer.asp_err(f"@{nm.text}: `{k.text}` in `lenient:` is not a body- or query-bound parameter", k, "a request-bound parameter", k.text, "lenient")
        if v.text != "true":
            typer.asp_err(f"@{nm.text}: `lenient:` lists a parameter with `true`; `{v.text}` lists none", v, "true", v.text, "lenient")
        i += 3
        if i < len(inner) and inner[i].text == ",":
            i += 1


def arg_expr(a):
    """An argument's expression: `expr`, or a constant argument's `constExpr` (D-149)."""
    return find(a, "expr") if name(a) == "arg" else next((c for c in children(a) if name(c) == "constExpr"), None)


def _env():
    from checker.typer import Env
    return Env()


def status_value(token) -> Optional[int]:
    """The status an integer literal spells in any of its forms (3.5: decimal, hexadecimal, binary, octal and
    underscored), or None for any other token."""
    if token.kind != "INT":
        return None
    try:
        return int(token.text.replace("_", ""), 0)
    except ValueError:
        return int(token.text.replace("_", ""))     # a decimal literal with leading zeros


def check_responses(typer, e, nm) -> None:
    """`responses: { Found: 200, Missing: 404 }`: the variant map's keys are judged as any VariantMap's (6.9; X-1173),
    and each value is the status of its variant, an integer literal from 100 to 599 (Platform 4.1; X-1182, D-1646)."""
    ts = [t for t in tokens(e) if t.kind != "NL"]
    if [t.text for t in ts] == ["null"]:
        return
    if not ts or ts[0].text != "{":
        typer.asp_err(f"@{nm.text}: `responses:` is a map written `{{ Variant: status }}`", ts[0] if ts else nm, "{ Variant: status }", " ".join(t.text for t in ts), "responses")
        return
    lit = e
    while not isinstance(lit, Token) and not (children(lit) and isinstance(children(lit)[0], Token) and children(lit)[0].text == "{"):
        kids = [c for c in children(lit) if not isinstance(c, Token)]
        if len(kids) != 1:
            return                             # not a map literal: the generic aspect rule has judged its type
        lit = kids[0]
    if isinstance(lit, Token):
        return
    kids = children(lit)
    keys = [tokens(k)[0] for k in kids if name(k) == "ident"] or [k for k in kids if isinstance(k, Token) and k.kind in ("LOWER", "UPPER", "KW")]
    values = [c for c in kids if name(c) in ("expr", "constExpr")]
    for k, v in zip(keys, values):
        vts = [t for t in tokens(v) if t.kind != "NL"]
        status = status_value(vts[0]) if len(vts) == 1 else None
        if status is None or not 100 <= status <= 599:
            shown = " ".join(t.text for t in vts)
            typer.asp_err(f"@{nm.text}: the status of `{k.text}` is `{shown}`; a response's status is an integer literal from 100 to 599 (Platform 4.1)", vts[0] if vts else k, "100..599", shown, "responses")


def check_failures(typer, e, nm) -> None:
    """`failures: { NoSuchOrder: 404 }`: each key a declared error, named once, each value a status 400 to 599."""
    ts = tokens(e)
    if not ts or ts[0].text != "{":
        typer.asp_err(f"@{nm.text}: `failures:` is a map written `{{ ErrorType: status }}`", ts[0] if ts else nm, "{ ErrorType: status }", " ".join(t.text for t in ts), "failures")
        return
    inner = [t for t in ts[1:-1] if t.kind != "NL"]
    seen = set()
    i = 0
    while i < len(inner):
        if i + 2 >= len(inner) or inner[i + 1].text != ":":
            typer.asp_err(f"@{nm.text}: `failures:` is a map written `{{ ErrorType: status }}`", inner[i], "ErrorType: status", inner[i].text, "failures")
            return
        k, v = inner[i], inner[i + 2]
        d = typer.table.get(k.text)
        if d is None or d.kind != "error":
            typer.asp_err(f"@{nm.text}: `{k.text}` in `failures:` is not a declared error", k, "an error declaration", k.text, "failures")
        elif k.text in seen:
            typer.asp_err(f"@{nm.text}: `{k.text}` is in `failures:` twice", k, "one entry per error", k.text, "failures")
        seen.add(k.text)
        status = status_value(v)
        if status is None or not 400 <= status <= 599:
            typer.asp_err(f"@{nm.text}: the status of `{k.text}` is `{v.text}`; a failure's status is 400 to 599", v, "400..599", v.text, "failures")
        i += 3
        if i < len(inner) and inner[i].text == ",":
            i += 1


# ---- route groups -----------------------------------------------------------------------------------------------------
def is_routes_of(d, m: str) -> bool:
    return d is not None and d.kind == "class" and d.name == "Routes" and d.module == KIT and m == "of"


def endpoint_of(typer, e) -> Tuple[Optional[str], object]:
    """What a `Routes.of` argument names: ("endpoint", Endpoint), ("group", const declaration) or (None, why)."""
    ts = [t for t in tokens(e) if t.kind != "NL"]
    texts = [t.text for t in ts]
    sig, uses, label = None, None, None
    if len(ts) == 1 and ts[0].kind == "LOWER":
        d = typer.table.get(ts[0].text)
        if d is not None and d.kind == "const":
            return "group", d
        if d is not None and d.kind == "func":
            sig, uses, label = d.sig, d.aspects, f"function {d.name}"
    elif len(ts) == 3 and texts[1] == "." and ts[2].kind == "LOWER":
        key = texts[0] + "." + texts[2]
        d = typer.table.get(key)
        if d is not None and d.kind == "const":
            return "group", d
        if d is not None and d.kind == "func":
            sig, uses, label = d.sig, d.aspects, f"function {key}"
        elif ts[0].kind == "UPPER":
            cd = typer.table.get(texts[0])
            if cd is not None and texts[2] in cd.methods:
                sig = cd.methods[texts[2]]
                uses, label = list(getattr(sig, "aspects", []) or []), f"method {key}"
    if sig is None:
        return None, "a name"
    for use in uses or []:
        app = kit_application(typer, use)
        if app is None:
            continue
        method, path_e, _, _ = app
        path = literal_text(path_e)
        if path is None:
            return None, label
        segments, problem = parse_template(path)
        if problem is not None:
            return "endpoint", None
        doms = {pn: domain_of(typer, pt) for pn, pt, _ in sig.params}
        segs = [{"literal": v} if k == "literal" else {"domain": doms.get(v) or {"string": [None, None]}} for k, v in segments]
        callers = [(pn, pt) for pn, pt, _ in sig.params if kit_type(typer, peel(pt), ("Identity",)) is not None]
        return "endpoint", Endpoint(label, method, path, segs, ts[0], callers, {pn: typer.decl_of(peel(pt)) for pn, pt in callers})
    return None, label


@contextmanager
def declared_in(typer, d):
    """Read names as the module that declares `d` sees them: a route group of another module names its endpoints and
    groups by its own imports (Platform 2.3, X-897; D-1133). The group's routes are the application's all the same."""
    if d.module == typer.module:
        yield
        return
    home = typer.dc.home_table(d)
    saved = (typer.table, typer.dc.table)
    typer.table = typer.dc.table = home
    try:
        yield
    finally:
        typer.table, typer.dc.table = saved


# the kit's `operations` group (Platform 6.6): what the interpreter's KIT_ENDPOINTS and the MIR serve for it
OPERATIONS = (("health", "/health"), ("ready", "/ready"), ("metrics", "/metrics"))


def operations_routes(at) -> List[Endpoint]:
    """The routes of the kit's `operations` group, `GET /health`, `/ready` and `/metrics` (Platform 6.6; D-1158). Its
    endpoints are declared in the kit, whose names a module loads only as it imports them, so they are given here,
    as both hosts give them, at `at`, where the group is named."""
    out = []
    for n, path in OPERATIONS:
        segments, _ = parse_template(path)
        out.append(Endpoint(f"the kit's operations route {n}", "GET", path, [{"literal": v} for _, v in segments], at, [], {}))
    return out


def group_routes(typer, d, seen, at=None) -> List[Endpoint]:
    """The endpoints of the route group `d`, its own groups' included, in argument order, each group once (`seen`
    holds (module, name) pairs), wherever each group is declared (Platform 2.3, 4.1; X-897, D-1133). The kit's
    `operations` gives its three routes, so a route of the program's at one of them conflicts (D-1158)."""
    out: List[Endpoint] = []
    key = (d.module, d.name)
    if key in seen:
        return out
    seen.add(key)
    if d.module == KIT and d.kind == "const" and d.name == "operations":
        return operations_routes(at if at is not None else tokens(d.node)[0])
    with declared_in(typer, d):
        inner = group_args(d)
        found = [endpoint_of(typer, e) for e in inner or [] if e is not None]
    for kind, what in found:
        if kind == "endpoint" and what is not None:
            out.append(what)
        elif kind == "group":
            out.extend(group_routes(typer, what, seen, at))
    return out


def group_args(d):
    """The argument expressions of a constant `Routes.of(...)` initialiser, or None."""
    if d.node is None:
        return None
    for n in walk(d.node):
        al = [c for c in children(n) if name(c) in ("argList", "constArgList")]
        if al and [t.text for t in tokens(n)][:4] == ["Routes", ".", "of", "("]:
            return [arg_expr(a) for a in children(al[0]) if name(a) in ("arg", "constArg")]
    return None


def group_unformed(typer, d, tok) -> bool:
    """A route group is a constant initialised with `Routes.of(...)` (Platform 4.1, PLAT-04-09; D-1156): one initialised
    otherwise (`const extras: Routes = raw`) would name routes no checker sees and no backend serves, so naming it as a
    group is E-TYP-040, at the name. Returns whether it was refused."""
    if group_args(d) is not None:
        return False
    typer.typ("E-TYP-040", f"`{d.name}` is named as a route group, but a route group is a constant initialised with `Routes.of(...)`: write `const {d.name}: Routes = Routes.of(...)`, naming its endpoints and groups (Platform 4.1)",
              tok, "a constant initialised with Routes.of", d.name, "Routes group", "PLAT-04-09")
    return True


def route_group(typer, d, al, env, member):
    """`Routes.of(a, b, ...)`: each argument names an endpoint or a group (a `Routes` constant); two routes of the
    group, its own groups' included, that match one request are `E-HTTP-001` (Platform 4.1, PLAT-04-09)."""
    routes: List[Endpoint] = []
    seen_groups = set()
    for e in [arg_expr(a) for a in children(al) if name(a) in ("arg", "constArg")] if al is not None else []:
        if e is None:
            continue
        kind, what = endpoint_of(typer, e)
        if kind is None:
            t = tokens(e)[0]
            typer.typ("E-TYP-040", f"`Routes.of` takes endpoints (functions or methods carrying @http or a specialisation) and route groups, named by declaration; `{' '.join(x.text for x in tokens(e))}` is neither", t, "an endpoint or a Routes group", " ".join(x.text for x in tokens(e)), "Routes.of", "PLAT-04-09")
            continue
        if kind == "endpoint":
            if what is not None:
                routes.append(what)
            continue
        if group_unformed(typer, what, tokens(e)[0]):
            continue
        typer.infer(e, env)
        routes.extend(group_routes(typer, what, seen_groups, tokens(e)[0]))
    for i, a in enumerate(routes):
        for b in routes[i + 1:]:
            if a.label != b.label and conflict({"method": a.method, "segments": a.segments}, {"method": b.method, "segments": b.segments}):
                http_rec(typer, "E-HTTP-001", f"{a.label} ({a.method} {a.path}) and {b.label} ({b.method} {b.path}) match the same request (Platform 4.1)", b.tok, b.label, f"{b.method} {b.path}", a.label)
    return d.as_named()


# v0.4 kit rules use resolved declarations, never an unqualified spelling.
def is_kit_type(typer, t, module, names):
    d = typer.decl_of(t)
    return d is not None and d.module == module and d.name in names


def page_result(typer, t):
    if is_kit_type(typer, t, 'fortis.web.ssr', ('Page',)):
        return True
    return (is_kit_type(typer, t, 'fortis.web.ssr', ('Html',)) and isinstance(t, Named)
            and len(t.args) == 1 and is_kit_type(typer, t.args[0], 'fortis.web.ssr', ('Body', 'Flow')))


def decoded_literal(tok):
    if tok.kind == 'RAW':
        return tok.text[3:-3]
    if tok.kind != 'STR' or '${' in tok.text:
        return None
    body = tok.text[1:-1]
    out = []
    i = 0
    while i < len(body):
        ch = body[i]
        if ch == '\\':
            i += 1
            if i == len(body): return None
            ch = {'n': '\n', 'r': '\r', 't': '\t', '0': '\0'}.get(body[i], body[i])
        out.append(ch)
        i += 1
    return ''.join(out)


def local_path_literal(typer, have, want, tok, what):
    from checker.literals import strip, assignable
    if not is_kit_type(typer, peel(want), KIT, ('LocalPath',)) or assignable(typer.dc, have, want)[0] is True:
        return False
    from checker.literals import is_strlit
    text = decoded_literal(tok) if is_strlit(strip(have)) else None
    if text is not None and text.startswith('/') and not text.startswith('//') and not any(c == '\\' or ord(c) <= 32 or 127 <= ord(c) <= 159 for c in text) and re.search(r'%(?![0-9a-fA-F]{2})', text) is None:
        typer.eff.add('alloc', 'proved', tok)
        return True
    typer.typ('E-TYP-040', f'{what} needs a proved local path literal; use `LocalPath.parse(text) or fail` (Platform 4.1)', tok, want.show(), have.show(), what)
    return True


def form_fields(typer, t):
    d = typer.decl_of(t)
    if d is None or d.kind != 'class' or d.module == 'fortis.prelude' or getattr(d, 'model_key', None):
        return None
    subst = typer.recv_subst(t, d)
    return [(n, typer.subst(ft, subst)) for n, (ft, _, _) in d.fields.items()]


def form_field_supported(typer, t):
    if isinstance(t, OptionalT):
        t = t.inner
        if isinstance(t, OptionalT): return False
    if is_kit_type(typer, t, 'fortis.host', ('Secret',)):
        inner = t.args[0] if isinstance(t, Named) and len(t.args) == 1 else None
        return inner == Named('String') or (isinstance(inner, Refined) and inner.base == Named('String') and inner.kind == 'scalars')
    return domain_of(typer, t) is not None


def check_form(typer, pt, place, method, body_count, nm, label, route, pn):
    if not is_kit_type(typer, pt, 'fortis.web.forms', ('Form',)):
        return False
    if place != 'body' or method not in ('POST', 'PUT', 'PATCH') or body_count != 1:
        http_rec(typer, 'E-HTTP-002', f'{label}: form parameter `{pn}` binds the whole body of POST, PUT or PATCH, beside no other body-bound parameter (Platform 4.1)', nm, label, route, pn)
    fields = form_fields(typer, pt.args[0]) if isinstance(pt, Named) and len(pt.args) == 1 else None
    if fields is None:
        http_rec(typer, 'E-HTTP-002', f'{label}: `{pn}` needs Form[T] with a class T (Platform 4.1)', nm, label, route, pn)
    else:
        for field, ft in fields:
            if not form_field_supported(typer, ft):
                http_rec(typer, 'E-HTTP-002', f'{label}: form field `{field}: {ft.show()}` is not an integer, String, Bool, payload-free enum, Secret[String] or one optional layer of those (Platform 4.1)', nm, label, route, field)
    return True


def shown_field(typer, recv, mtok, al):
    if mtok.text not in ('text', 'error', 'input') or not is_kit_type(typer, recv, 'fortis.web.forms', ('Shown',)):
        return
    args = use_args_from_list(al)
    e = next((e for n, e in args if n == 'field'), None)
    if e is None: e = next((e for n, e in args if n is None), None)
    ts = tokens(e) if e is not None else []
    value = decoded_literal(ts[0]) if len(ts) == 1 else None
    fields = form_fields(typer, recv.args[0]) if isinstance(recv, Named) and len(recv.args) == 1 else None
    if value is None or fields is None or value not in dict(fields):
        typer.typ('E-FORM-001', f'Shown.{mtok.text} needs a string literal naming a field of its form class; write the field name in quotes (Platform 4.1)', ts[0] if ts else mtok, 'a literal field name', value or 'an expression', recv.show(), 'PLAT-04-10')


def use_args_from_list(al):
    out = []
    for a in children(al) if al is not None else []:
        if name(a) not in ('arg', 'constArg'): continue
        ts = direct_tokens(a)
        out.append((ts[0].text if len(ts) > 1 and ts[1].text == ':' else None, arg_expr(a)))
    return out


def limit_value(e, lookup):
    """Resolve a metadata constant, peeling syntax wrappers and grouping at every step."""
    seen = set()
    while True:
        kids = children(e)
        if len(kids) == 1 and not hasattr(kids[0], "text"):
            e = kids[0]
            continue
        if len(kids) == 3 and getattr(kids[0], "text", None) == "(" and getattr(kids[2], "text", None) == ")":
            e = kids[1]
            continue
        ts = tokens(e)
        key = "".join(t.text for t in ts)
        if key in seen:
            return e
        value = lookup(key)
        if value is None:
            return e
        seen.add(key)
        e = value


def limit_constant(typer, key):
    declaration = typer.table.get(key)
    return find(declaration.node, "constExpr") if declaration is not None and declaration.kind == "const" and declaration.node is not None else None


def limit_fields(e):
    """The direct fields of a limits record or constructor, never a nested record's fields."""
    ts = tokens(e)
    if ts and ts[0].text == "{":
        record = find(e, "recordLit")
        if record is not None:
            keys = [tokens(k)[0].text for k in children(record) if name(k) == "ident"]
            values = [c for c in children(record) if name(c) == "expr"]
            return list(zip(keys, values))
    al = find(e, "argList") or find(e, "constArgList")
    if al is not None:
        return [(direct_tokens(a)[0].text, find(a, "expr") or find(a, "constExpr"))
                for a in children(al) if name(a) in ("arg", "constArg") and len(direct_tokens(a)) > 1 and direct_tokens(a)[1].text == ":"]
    return []


def limit_record(typer, pt, e, env, aspect):
    """HTTP metadata's nested records initialise only the kit's visible limit classes (X-1050)."""
    d = typer.decl_of(peel(pt))
    if d is None or d.module != KIT or d.name not in ("HttpLimits", "Rate") or tokens(e)[0].text != "{":
        return False
    given = set()
    for key, value in limit_fields(e):
        if key in given or key not in d.fields:
            typer.asp_err(f"@{aspect}: unknown or repeated limit field `{key}`", tokens(value)[0], "a declared field once", key, key)
            continue
        given.add(key)
        ft = d.fields[key][0]
        if not limit_record(typer, ft, value, env, aspect):
            typer.type_aspect_arg(key, ft, value, env, aspect, key)
            typer.expect(typer.infer(value, env, expected=ft), ft, tokens(value)[0], f"limit `{key}`")
    for key, (_, _, default) in d.fields.items():
        if not default and key not in given:
            typer.asp_err(f"@{aspect}: limit field `{key}` is required", tokens(e)[0], key, "absent", key)
    return True


def limit_duration(typer, e, seen=()):
    """Read a constant duration exactly, including grouped literals and named constants."""
    ts = [t for t in tokens(e) if t.kind not in ("NL", "NEWLINE")]
    if len(ts) == 1:
        token = ts[0]
        text = token.text.replace("_", "")
        if token.kind == "DUR":
            match = re.fullmatch(r"([0-9]+)(ns|us|ms|s|min|h)", text)
            return int(match[1]) * {"ns":1,"us":1000,"ms":1000000,"s":1000000000,"min":60000000000,"h":3600000000000}[match[2]] if match else None
        if token.kind == "INT":
            try: return int(text)
            except ValueError: return None
        if token.text not in seen:
            decl = typer.table.get(token.text)
            if decl is not None and decl.kind == "const" and decl.node is not None:
                value = find(decl.node,"constExpr")
                if value is not None: return limit_duration(typer,value,(*seen,token.text))
        return None
    kids = children(e)
    if len(kids) == 1: return limit_duration(typer,kids[0],seen)
    if len(kids) == 3 and getattr(kids[0],"text",None) == "(": return limit_duration(typer,kids[1],seen)
    if len(kids) == 2 and getattr(kids[0],"text",None) in ("-","+"):
        value = limit_duration(typer,kids[1],seen)
        return None if value is None else -value if kids[0].text == "-" else value
    return None


def limit_integer(typer, e):
    """The route table's integer constants use the checker's ordinary constant folding."""
    value = typer.dc.const_int(e)
    if value is not None:
        return value
    e = limit_value(e, lambda key: limit_constant(typer, key))
    value = typer.dc.const_int(e)
    if value is not None:
        return value
    kids = children(e)
    if not kids or len(kids) % 2 == 0:
        return None
    value = limit_integer(typer, kids[0]) if not hasattr(kids[0], "text") else None
    if value is None:
        return None
    for op, operand in zip(kids[1::2], kids[2::2]):
        rhs = limit_integer(typer, operand)
        if rhs is None:
            return None
        if op.text == "+": value += rhs
        elif op.text == "-": value -= rhs
        elif op.text == "*": value *= rhs
        elif op.text in ("/", "%") and rhs != 0:
            quotient = (abs(value) // abs(rhs)) * (1 if (value >= 0) == (rhs >= 0) else -1)
            value = quotient if op.text == "/" else value - quotient * rhs
        else: return None
    return value


def check_limits(typer, e, label, route, seen=None):
    """Positive constant durations in route metadata, including named constants (X-1050)."""
    e = limit_value(e, lambda key: limit_constant(typer, key))
    ts = tokens(e)
    if len(ts) == 1 and ts[0].text == "null":
        return
    kids = children(e)
    constructor = len(kids) >= 3 and name(kids[0]) == "typeRef" and getattr(kids[1], "text", None) == "(" and getattr(kids[-1], "text", None) == ")"
    if name(e) != "recordLit" and not constructor:
        http_rec(typer, "E-HTTP-005", f"{label}: limits must have an evaluable constant value (Platform 4.1)", ts[0], label, route, "limits")
        return
    for key, value in limit_fields(e):
        if key == "rate":
            check_limits(typer, value, label, route, seen)
        elif key in ("bodyBytes", "requests") and limit_integer(typer, value) is None:
            http_rec(typer, "E-HTTP-005", f"{label}: `{key}` must have an evaluable constant value (Platform 4.1)", tokens(value)[0], label, route, key)
        elif key in ("timeout", "per"):
            duration = limit_duration(typer,value)
            if (duration is not None and duration <= 0) or (duration is None and [t.text for t in tokens(limit_value(value, lambda key: limit_constant(typer, key)))] != ["null"]):
                http_rec(typer, "E-HTTP-005", f"{label}: `{key}` must be an evaluable positive constant duration (Platform 4.1; X-1050)", tokens(value)[0], label, route, key)
