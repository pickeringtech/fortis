"""The OpenAPI documents `fortis openapi` writes, against the official schema and against the running services
(X-1409; Platform 4.4, PLAT-04-02, PLAT-04-07 and PLAT-04-11; the OpenAPI design's 1.3.8, items 2 and 3).

    python3 -I conformance/tools/openapi_check.py [--json] [--documents-only] [--backend B]... [--service NAME]...

**Valid OpenAPI.** Every file of reference/schemas/openapi-3.1/ that its README lists must have the SHA-256 the
README records. Every document under tests/cases/openapi/documents/, and every document the contract below
generates, must validate against the official schema of OpenAPI 3.1 documents with its schema-object dialect
(`schema-base`), by the repository's own validator (json_schema.py), and every `$ref` in it must name something in
it. `--documents-only` stops there: the gate's quick tier.

**The contract.** Each file of tests/cases/openapi/exchanges/ names a service package, how to start it (its
environment, the files its data root holds, loopback upstreams it calls) and a list of steps: requests, each with
the status the exchange expects, and actions between them (a database file replaced by a directory and restored,
SQL run on a database file). For each service the check writes its document with `fortis openapi` (or reads the
document the file names, where the toolchain has no generator yet) and, on the interpreter, the VM and native code,
starts the service on a loopback port, takes each step, and requires of every answer:

- the request matches at most one operation, by the host's own rule (literal segments, and each path parameter's
  value within its schema), and the expected status;
- the status is listed for that operation, or among the host's own answers (`x-fortis-host-responses`); there is no
  `default` to hide behind;
- `Content-Type` is one the response lists, or absent with an empty body when it lists none;
- the body validates against that media type's schema (a problem's `code` against its status's enumeration too);
- every header the response lists is present, unless the header says `required: false`;
- a request that carried a credential of one scheme and was served (2xx) went to an operation whose `security` lists
  that scheme, and one without a credential was not served by an operation that requires one;
- a JSON request body the service took (2xx) is one the operation's `requestBody` admits, as the document is never
  narrower than the decoder.

Then coverage: the steps of a file must reach every operation, every success response (below 400) and every
declared failure (each code of `x-fortis-errors`, at its status), and each scheme an operation requires must
authenticate a request once. What a file cannot reach (a database that is busy) it lists under `unreached` with the
reason; a listed item that is reached, or that names nothing in the document, is a failure too. A backend on which a
recorded defect stops the service is listed under `known` with the defect's ID: its problems are reported and do not
fail the check, and a run without them does, so the entry goes when the defect is fixed. Last, planted faults: each
service's document is changed in ways the contract must notice (a status it answered removed, a field's type
changed, a scheme dropped, a code removed from a status's enumeration), and the transcript of the first backend
without problems is judged again against each; a fault that is not caught is a failure of the check itself.

`--backend` (repeatable) limits the backends, `--service` the exchange files (by file name without `.json`). The
services are judged at once (`--jobs N`, or the gate's FORTIS_JOBS), each on its backends in turn.
`--json` writes build/openapi.json. Its own tests are tests/python/http_kit/test_openapi_check.py.
"""
from __future__ import annotations

import copy
import hashlib
import http.client
import http.server
import json
import re
import sqlite3
import subprocess
import sys
import threading
import time
from contextlib import closing
from pathlib import Path
from typing import Dict, List, Optional, Tuple
from urllib.parse import unquote, urlsplit

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE))
import hostcmd  # noqa: E402  (how this host starts the toolchain and stops a served program; D-1789, X-1232)
import json_schema  # noqa: E402
import parallel  # noqa: E402
import service_check as service  # noqa: E402  (a served program on a free loopback port; D-1041)

VENDORED = ROOT / "reference" / "schemas" / "openapi-3.1"
SCHEMA_BASE = "https://spec.openapis.org/oas/3.1/schema-base/2026-11-05"
CASES = ROOT / "tests" / "cases" / "openapi"
DOCUMENTS = CASES / "documents"           # the generator's goldens (stream API1)
SAMPLES = CASES / "samples"               # hand-written documents of the design's shape, the check's own fixtures
EXCHANGES = CASES / "exchanges"
WORK = ROOT / "build" / "openapi"
FORTIS = ROOT / "bin" / "fortis"
FORTISC = Path(hostcmd.executable(ROOT / "compiler" / "target" / "release" / "fortisc"))
BACKENDS = ("interpreter", "vm", "native")
METHODS = ("get", "put", "post", "delete", "options", "head", "patch", "trace")
JSON_TYPES = ("application/json", "application/problem+json")
PLACEHOLDER = re.compile(r"\$\{(file|cookie|upstream):([^}]*)\}")


class CheckError(Exception):
    """The check cannot run: a vendored file differs, an exchange file is malformed, a service did not start."""


# ------------------------------------------------------------------ the vendored schemas

def vendored_files(readme: Path = VENDORED / "README.md") -> List[Tuple[str, str, str]]:
    """(file, URL, SHA-256) of each row of the vendored folder's README table."""
    rows = re.findall(r"^\| `([^`]+)` \| `([^`]+)` \| `([0-9a-f]{64})` \|$", readme.read_text(encoding="utf-8"), re.M)
    if not rows:
        raise CheckError(f"{readme.relative_to(ROOT).as_posix()} lists no vendored file")
    return rows


def vendored_problems(folder: Path = VENDORED) -> List[str]:
    """Each vendored file whose bytes are not those the README records, or that is missing."""
    problems = []
    for name, _, digest in vendored_files(folder / "README.md"):
        path = folder / name
        if not path.is_file():
            problems.append(f"{name}: missing")
        elif hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            problems.append(f"{name}: its SHA-256 is not the one the README records")
    return problems


def registry(folder: Path = VENDORED) -> json_schema.Registry:
    """A registry of the vendored schemas, each under its own `$id`, refused when a file's hash differs."""
    problems = vendored_problems(folder)
    if problems:
        raise CheckError("the vendored OpenAPI schemas: " + "; ".join(problems))
    found = json_schema.Registry()
    for name, url, _ in vendored_files(folder / "README.md"):
        uri = found.add(json.loads((folder / name).read_text(encoding="utf-8")))
        if uri != url:
            raise CheckError(f"{name}: its $id is {uri}, not the URL the README gives ({url})")
    return found


# ------------------------------------------------------------------ valid OpenAPI

def refs(node, at=""):
    """(location, reference) of every `$ref` in a document."""
    if isinstance(node, dict):
        for key, value in node.items():
            if key == "$ref" and isinstance(value, str):
                yield at, value
            else:
                yield from refs(value, f"{at}/{json_schema.pointer_token(key)}")
    elif isinstance(node, list):
        for i, value in enumerate(node):
            yield from refs(value, f"{at}/{i}")


def document_problems(schemas: json_schema.Registry, document) -> List[str]:
    """Why a document is not a valid OpenAPI 3.1 document: the official schema's reasons, and each `$ref` that names
    nothing in it (the official schema leaves references unchecked)."""
    problems = [str(e) for e in schemas.validate(document, SCHEMA_BASE)]
    for at, target in refs(document):
        if not target.startswith("#"):
            problems.append(f"{at or '/'}: the reference {target} leaves the document")
        elif resolve(document, target) is None:
            problems.append(f"{at or '/'}: the reference {target} names nothing")
    if document.get("openapi") != "3.1.1":
        problems.append(f"/openapi: {json.dumps(document.get('openapi'))} is not the pinned version 3.1.1 (PLAT-04-07)")
    return problems


def resolve(document, ref: str):
    """The node a local reference (`#/components/schemas/Order`) names in a document, or None."""
    node = document
    for token in ref[1:].split("/")[1:] if ref.startswith("#/") else ([] if ref == "#" else [None]):
        if token is None:
            return None
        token = unquote(token).replace("~1", "/").replace("~0", "~")
        if isinstance(node, dict) and token in node:
            node = node[token]
        elif isinstance(node, list) and token.isdigit() and int(token) < len(node):
            node = node[int(token)]
        else:
            return None
    return node


def followed(document, node):
    """A response, header or parameter object, its `$ref` followed (within the document)."""
    seen = 0
    while isinstance(node, dict) and "$ref" in node and seen < 20:
        node = resolve(document, node["$ref"])
        seen += 1
    return node


# ------------------------------------------------------------------ operations and the host's matching

class Operation:
    """One operation of a document: its method, template and the pointer to it."""

    def __init__(self, method: str, template: str, op: dict):
        self.method, self.template, self.op = method.upper(), template, op
        self.segments = template.strip("/").split("/") if template.strip("/") else []
        self.pointer = json_schema.pointer("paths", template, method)

    @property
    def name(self) -> str:
        return f"{self.method} {self.template}"


def operations(document) -> List[Operation]:
    out = []
    for template, item in sorted((document.get("paths") or {}).items()):
        for method in METHODS:
            if isinstance(item.get(method), dict):
                out.append(Operation(method, template, item[method]))
    return out


def parameter_value(text: str, schema, schemas, uri):
    """A path segment as the JSON value its parameter's schema describes, or None when the host would not take it:
    an integer in decimal, `true` or `false`, otherwise the decoded text."""
    kinds = set()

    def collect(s, depth=0):
        if not isinstance(s, dict) or depth > 10:
            return
        if "$ref" in s and s["$ref"].startswith("#"):
            collect(resolve(schemas.resources[uri].root, s["$ref"]), depth + 1)
        t = s.get("type")
        kinds.update(t if isinstance(t, list) else [t] if t else [])
        for key in ("oneOf", "anyOf", "allOf"):
            for branch in s.get(key, ()):
                collect(branch, depth + 1)
        if "enum" in s or "const" in s:
            kinds.add("string")

    collect(schema)
    if "integer" in kinds and re.fullmatch(r"-?(0|[1-9][0-9]*)", text):
        return int(text)
    if "boolean" in kinds and text in ("true", "false"):
        return text == "true"
    if "string" in kinds or not kinds:
        return unquote(text)
    return None


def match(document, schemas, uri, method: str, path: str):
    """(the operation a request matches, or None; whether some template matches its path at all). A literal segment
    is preferred to a parameter at the first place two templates differ, as the host prefers it; two templates that
    still both match make the request ambiguous, reported by the caller."""
    segments = [s for s in urlsplit(path).path.strip("/").split("/")] if urlsplit(path).path.strip("/") else []
    if not all(well_encoded(s) for s in segments):
        return None, False, []                     # the host's 400 http.bad_path, before any route is matched
    candidates = []
    for template, item in (document.get("paths") or {}).items():
        shape = template.strip("/").split("/") if template.strip("/") else []
        if len(shape) != len(segments):
            continue
        params = {}
        for op in [item.get(m) for m in METHODS if isinstance(item.get(m), dict)][:1]:
            for p in list(item.get("parameters") or []) + list(op.get("parameters") or []):
                p = followed(document, p)
                if isinstance(p, dict) and p.get("in") == "path":
                    params[p.get("name")] = p
        literal, ok = [], True
        for want, got in zip(shape, segments):
            name = re.fullmatch(r"\{([^{}]+)\}", want)
            if not name:
                ok = ok and want == got
                literal.append(True)
                continue
            literal.append(False)
            p = params.get(name.group(1))
            if p is None or "schema" not in p:
                ok = ok and bool(got)
                continue
            value = parameter_value(got, p["schema"], schemas, uri)
            pointer_to = json_schema.pointer("paths", template)
            ok = ok and value is not None and schemas.valid(value, f"{uri}#{pointer_to}/" + pointer_of_schema(item, p))
        if ok:
            candidates.append((literal, template))
    if not candidates:
        return None, False, []
    best = max(candidates, key=lambda c: c[0])
    tied = [t for lit, t in candidates if lit == best[0]]
    template = best[1]
    item = document["paths"][template]
    op = item.get(method.lower())
    return (Operation(method.lower(), template, op) if isinstance(op, dict) else None), True, sorted(tied)


def well_encoded(segment: str) -> bool:
    """Whether a path segment's percent-encoding is well formed and decodes to UTF-8, as the host requires before it
    matches a route."""
    if re.search(r"%(?![0-9A-Fa-f]{2})", segment):
        return False
    try:
        unquote(segment, errors="strict")
    except UnicodeDecodeError:
        return False
    return True


def pointer_of_schema(item, parameter) -> str:
    """The pointer, below a path item, of a path parameter's schema (the parameter as the item or an operation lists
    it; a parameter reached by `$ref` is validated through the item's first operation's copy)."""
    for i, p in enumerate(item.get("parameters") or []):
        if p is parameter:
            return f"parameters/{i}/schema"
    for method in METHODS:
        op = item.get(method)
        if isinstance(op, dict):
            for i, p in enumerate(op.get("parameters") or []):
                if p is parameter:
                    return f"{method}/parameters/{i}/schema"
    raise CheckError("a path parameter reached by $ref is not supported by this check")


def listed(responses: dict, status: int) -> Optional[str]:
    """The key of `responses` that lists a status (`404`, or a range `4XX`), or None."""
    if str(status) in responses:
        return str(status)
    if f"{str(status)[0]}XX" in responses:
        return f"{str(status)[0]}XX"
    return None


# ------------------------------------------------------------------ judging one answer

def media(content_type: Optional[str]) -> Optional[str]:
    return content_type.split(";")[0].strip().lower() if content_type else None


def header(headers: List[Tuple[str, str]], name: str) -> Optional[str]:
    for k, v in headers:
        if k.lower() == name.lower():
            return v
    return None


# the error page a page route answers with (web.error_document, Platform 4.2): its status, then its failure code
ERROR_PAGE = re.compile(r"<h1>(\d{3})</h1><p>([a-z][a-z0-9_]*(?:\.[a-z0-9_]+)+)</p>")


def failure_code(record: dict) -> Optional[str]:
    """The failure code an answer carries: a problem's `code`, or the code an error page shows."""
    got = media(header(record["headers"], "Content-Type"))
    if got in JSON_TYPES:
        try:
            body = json.loads(record["body"])
        except ValueError:
            return None
        return body.get("code") if isinstance(body, dict) and record["status"] >= 400 else None
    if got == "text/html" and record["status"] >= 400:
        found = ERROR_PAGE.search(record["body"])
        return found.group(2) if found and found.group(1) == str(record["status"]) else None
    return None


def judge(document, schemas, uri, record: dict, schemes: Dict[str, str]) -> dict:
    """One answer against the document. `record` holds the request (`method`, `path`, `credential`: the scheme its
    credential belongs to, or None; `expect`: the status the exchange expects) and the answer (`status`, `headers`
    as (name, value) pairs, `body` as text). Returns the judged record: the operation matched, the response key,
    the problem code, and its `problems`."""
    problems = []
    method, path, status = record["method"], record["path"], record["status"]
    where = f"{method} {path} -> {status}"
    op, matched_path, tied = match(document, schemas, uri, method, path)
    if len(tied) > 1:
        problems.append(f"{where}: the request matches {len(tied)} templates alike: {', '.join(tied)}")
    if record.get("expect") is not None and status not in (record["expect"] if isinstance(record["expect"], list) else [record["expect"]]):
        problems.append(f"{where}: the exchange expects {record['expect']}; the body was {record['body'][:300]!r}")
    response, key, pointer_to, own = None, None, None, None
    if op is not None:
        own = listed(op.op.get("responses") or {}, status)
        if own is not None:
            key, response = own, followed(document, op.op["responses"][own])
            pointer_to = f"{op.pointer}/responses/{json_schema.pointer_token(own)}"
    if response is None:
        ref = next((r for r in document.get("x-fortis-host-responses") or [] if re.search(rf"\b{status}$", r)), None)
        if ref is not None and isinstance(followed(document, {"$ref": ref}), dict):
            key, response, pointer_to = str(status), followed(document, {"$ref": ref}), ref[1:]
        else:
            what = op.name if op is not None else ("no operation of the path (the method)" if matched_path else "no operation")
            problems.append(f"{where}: the status is listed neither for {what} nor among the host's answers")
    code = None
    if isinstance(response, dict):
        problems += answer_problems(document, schemas, uri, where, record, response, pointer_to)
        code = failure_code(record)
    if op is not None and record.get("credential") and 200 <= status < 300 and op.op.get("security") is not None:
        allowed = {name for alternative in op.op["security"] for name in alternative}
        if record["credential"] not in allowed:
            problems.append(f"{where}: served with a credential of the scheme {record['credential']}, which the "
                            f"operation's security does not list ({', '.join(sorted(allowed)) or 'none'})")
    if op is not None and not record.get("credential") and 200 <= status < 300 and op.op.get("security"):
        if not any(alternative == {} for alternative in op.op["security"]):
            problems.append(f"{where}: served without a credential, though the operation requires one")
    if op is not None and 200 <= status < 300:
        problems += request_problems(document, schemas, uri, where, op, record.get("request"))
    if record.get("credential") and record["credential"] not in schemes:
        problems.append(f"{where}: the credential's scheme {record['credential']} is not among the document's securitySchemes")
    return {"method": method, "path": path, "status": status, "operation": op.name if op else None,
            "response": own, "code": code, "credential": record.get("credential"),
            "secured": bool(op is not None and op.op.get("security")), "problems": problems}


def request_problems(document, schemas, uri, where, op: Operation, request: Optional[dict]) -> List[str]:
    """A JSON request body the service took must be one the operation's `requestBody` admits: the document is never
    narrower than the decoder (the design's 1.3.3)."""
    if not request or request.get("body") is None:
        return []
    got = media(request.get("content_type"))
    content = ((followed(document, op.op.get("requestBody")) or {}).get("content") or {})
    name = next((k for k in content if media(k) == got), None)
    if got not in JSON_TYPES or name is None or "schema" not in (content[name] or {}):
        return []
    try:
        value = json.loads(request["body"])
    except ValueError:
        return [f"{where}: the service took a request body that is not JSON"]
    at = f"{uri}#{op.pointer}/requestBody/content/{json_schema.pointer_token(name)}/schema"
    return [f"{where}: the service took a request body its requestBody schema refuses: {e}" for e in schemas.validate(value, at)[:5]]


def answer_problems(document, schemas, uri, where, record, response, pointer_to) -> List[str]:
    """The answer's media type, body and headers against the response the document lists for its status."""
    problems = []
    got = media(header(record["headers"], "Content-Type"))
    content = response.get("content") or {}
    if not content:
        if got is not None and record["body"]:
            problems.append(f"{where}: the response lists no content, but the answer has a {got} body")
    elif got not in {media(k) for k in content}:
        problems.append(f"{where}: Content-Type {got} is not among the response's {', '.join(sorted(content))}")
    else:
        name = next(k for k in content if media(k) == got)
        schema = (content[name] or {}).get("schema")
        if schema is not None:
            if got in JSON_TYPES or got.endswith("+json"):
                try:
                    value = json.loads(record["body"])
                except ValueError as error:
                    problems.append(f"{where}: the {got} body is not JSON: {error}")
                    value = None
                    schema = None
            else:
                value = record["body"]
            if schema is not None:
                at = f"{uri}#{pointer_to}/content/{json_schema.pointer_token(name)}/schema"
                if "$ref" in (resolve(document, "#" + pointer_to) or {}):
                    target = resolve(document, "#" + pointer_to)["$ref"]
                    at = f"{uri}{target}/content/{json_schema.pointer_token(name)}/schema"
                for error in schemas.validate(value, at)[:5]:
                    problems.append(f"{where}: the body does not match the {got} schema: {error}")
    for name, spec in (response.get("headers") or {}).items():
        spec = followed(document, spec)
        if isinstance(spec, dict) and spec.get("required") is False:
            continue
        if header(record["headers"], name) is None:
            problems.append(f"{where}: the header {name} the response lists is missing")
    return problems


# ------------------------------------------------------------------ coverage

def wanted(document) -> Dict[str, str]:
    """What the exchanges must reach, by key: each operation (`GET /orders`), each success response
    (`GET /orders 200`), each declared failure (`GET /orders/{id} 404 orders.no_such_order`) and each security
    scheme an operation requires (`scheme bearer`), with what it is."""
    out = {}
    for op in operations(document):
        out[op.name] = "the operation"
        for key, response in (op.op.get("responses") or {}).items():
            response = followed(document, response) or {}
            if key[0] in "123":
                out[f"{op.name} {key}"] = "a success response"
            for code in (response.get("x-fortis-errors") or {}):
                out[f"{op.name} {key} {code}"] = "a declared failure"
    used = {name for op in operations(document) for alternative in (op.op.get("security") or []) for name in alternative}
    for name in ((document.get("components") or {}).get("securitySchemes") or {}):
        if name in used:                      # a scheme no operation requires authenticates nothing
            out[f"scheme {name}"] = "a security scheme"
    return out


def reached(judged: List[dict]) -> set:
    out = set()
    for r in judged:
        if r["operation"] is None or r["response"] is None:
            continue
        out.add(r["operation"])
        out.add(f"{r['operation']} {r['response']}")
        if r["code"]:
            out.add(f"{r['operation']} {r['response']} {r['code']}")
        if r["credential"] and r["secured"] and 200 <= r["status"] < 300:
            out.add(f"scheme {r['credential']}")
    return out


def coverage_problems(document, judged: List[dict], unreached: Dict[str, str]) -> List[str]:
    """What the exchanges leave out without saying why, and what they say they cannot reach but do, or that names
    nothing in the document."""
    want, got = wanted(document), reached(judged)
    problems = [f"not reached: {key} ({what}); add a step that reaches it, or list it under `unreached` with the reason"
                for key, what in sorted(want.items()) if key not in got and key not in unreached]
    problems += [f"`unreached` lists {key}, which is reached: remove it" for key in sorted(unreached) if key in got]
    problems += [f"`unreached` lists {key}, which the document does not have" for key in sorted(unreached) if key not in want]
    return problems


# ------------------------------------------------------------------ planted faults

def planted(document, schemas_factory, uri, transcript: List[dict], schemes) -> List[Tuple[str, Optional[str]]]:
    """(the fault, how the contract caught it, or None when it did not), for each fault planted in a copy of the
    document: a status an operation answered removed, a field of a body's schema given another type, a scheme
    that authenticated dropped, and a code removed from the enumeration of the status that answered it."""
    faults = []
    first = lambda pred: next((r for r in transcript if pred(r)), None)  # noqa: E731
    base = [judge(document, schemas_factory(document), uri, r, schemes) for r in transcript]
    answered = [(r, j) for r, j in zip(transcript, base) if j["response"] and not j["problems"]]
    if answered:
        r, j = next(((r, j) for r, j in answered if j["status"] >= 400), answered[0])
        method, template = j["operation"].split(" ", 1)

        def drop(d, method=method, template=template, key=j["response"]):
            del d["paths"][template][method.lower()]["responses"][key]
        faults.append((f"drop {j['response']} from {j['operation']}", drop, None))
    bodied = [(r, j) for r, j in answered if 200 <= r["status"] < 300 and media(header(r["headers"], "Content-Type")) == "application/json"]
    for r, j in bodied:
        try:
            body = json.loads(r["body"])
        except ValueError:
            continue
        if isinstance(body, dict) and body:
            field = sorted(body)[0]
            method, template = j["operation"].split(" ", 1)

            def retype(d, method=method, template=template, key=j["response"], field=field):
                schema = d["paths"][template][method.lower()]["responses"][key]["content"]["application/json"]["schema"]
                target = followed(d, schema) if "$ref" in schema else schema
                target.setdefault("properties", {})[field] = {"type": "boolean"}
            faults.append((f"make {field} of {j['operation']}'s {j['response']} body a Boolean", retype, None))
            break
    scheme = first(lambda r: r.get("credential") and 200 <= r["status"] < 300)
    if scheme is not None:
        name = scheme["credential"]

        def unscheme(d, name=name):
            d.get("components", {}).get("securitySchemes", {}).pop(name, None)
            for op in operations(d):
                if op.op.get("security") is not None:
                    op.op["security"] = [a for a in op.op["security"] if name not in a] or [{}]
        faults.append((f"drop the scheme {name}", unscheme, None))
    coded = [(r, j) for r, j in answered if j["code"]]
    for r, j in coded:
        method, template = j["operation"].split(" ", 1)
        response = followed(document, document["paths"][template][method.lower()]["responses"][j["response"]])
        schema = ((response.get("content") or {}).get("application/problem+json") or {}).get("schema") or {}
        enum = ((schema.get("properties") or {}).get("code") or {}).get("enum")
        if enum and j["code"] in enum and len(enum) > 1:
            def narrow(d, method=method, template=template, key=j["response"], code=j["code"]):
                response = followed(d, d["paths"][template][method.lower()]["responses"][key])
                values = response["content"]["application/problem+json"]["schema"]["properties"]["code"]["enum"]
                values.remove(code)
            faults.append((f"remove {j['code']} from {j['operation']}'s {j['response']}", narrow, None))
            break
    # what the unchanged document already gives, coverage included, so a fault is caught only by what it changes
    before = {p for j in base for p in j["problems"]} | set(coverage_problems(document, base, {}))
    out = []
    for name, plant, _ in faults:
        changed = copy.deepcopy(document)
        plant(changed)
        registry_ = schemas_factory(changed)
        found = []
        for r in transcript:
            found += judge(changed, registry_, uri, r, schemes)["problems"]
        found += coverage_problems(changed, [judge(changed, registry_, uri, r, schemes) for r in transcript], {})
        new = [p for p in found if p not in before]
        out.append((name, new[0] if new else None))
    return out


# ------------------------------------------------------------------ serving

class Upstreams:
    """Loopback HTTP servers a service calls, each answering every path with its body, after a delay for the paths
    given (`{"north": {"body": "north 17", "delays": {"/slow": 4}}}`)."""

    def __init__(self, spec: Dict[str, dict]):
        self.servers, self.threads, self.urls = [], [], {}
        for name, answer in sorted(spec.items()):
            class Handler(http.server.BaseHTTPRequestHandler):
                said = answer

                def do_GET(self):
                    time.sleep(self.said.get("delays", {}).get(self.path, 0))
                    body = self.said.get("body", "").encode("utf-8")
                    try:
                        self.send_response(self.said.get("status", 200))
                        self.send_header("Content-Length", str(len(body)))
                        self.end_headers()
                        self.wfile.write(body)
                    except (BrokenPipeError, ConnectionResetError):
                        pass

                def log_message(self, *args):
                    pass
            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
            server.daemon_threads = True
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            self.servers.append(server)
            self.threads.append(thread)
            self.urls[name] = f"http://127.0.0.1:{server.server_port}"

    def close(self):
        for server in self.servers:
            server.shutdown()
            server.server_close()


def expand(value, cookies: Dict[str, str], upstreams: Dict[str, str]):
    """A value of an exchange file with its placeholders filled in: `${file:PATH#POINTER}` (a value of a JSON file of
    the repository), `${cookie:NAME}` (the last value a `Set-Cookie` gave NAME), `${upstream:NAME}` (an upstream's URL)."""
    if isinstance(value, dict):
        return {k: expand(v, cookies, upstreams) for k, v in value.items()}
    if isinstance(value, list):
        return [expand(v, cookies, upstreams) for v in value]
    if not isinstance(value, str):
        return value

    def fill(m):
        kind, what = m.group(1), m.group(2)
        if kind == "file":
            path, _, at = what.partition("#")
            found = resolve(json.loads((ROOT / path).read_text(encoding="utf-8")), "#" + at)
            if not isinstance(found, str):
                raise CheckError(f"${{file:{what}}} names no text")
            return found
        if kind == "cookie":
            if what not in cookies:
                raise CheckError(f"no answer has set the cookie {what} yet")
            return cookies[what]
        if what not in upstreams:
            raise CheckError(f"no upstream {what}")
        return upstreams[what]
    return PLACEHOLDER.sub(fill, value)


def request_header(headers: Dict[str, str], name: str) -> Optional[str]:
    return next((v for k, v in headers.items() if k.lower() == name.lower()), None)


def merged(credential: Dict[str, str], step: Dict[str, str]) -> Dict[str, str]:
    """A step's headers over its credential's, except `Cookie`, whose values are joined: a session cookie beside a
    CSRF cookie."""
    out = dict(credential)
    for name, value in step.items():
        same = next((k for k in out if k.lower() == name.lower()), None)
        if same is not None and name.lower() == "cookie":
            out[same] = f"{out[same]}; {value}"
        else:
            out.pop(same, None)
            out[name] = value
    return out


def send(port: int, method: str, path: str, headers: Dict[str, str], body: Optional[bytes]) -> dict:
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
    try:
        connection.request(method, path, body=body, headers=headers)
        answer = connection.getresponse()
        return {"status": answer.status, "headers": answer.getheaders(), "body": answer.read().decode("utf-8", "replace")}
    finally:
        connection.close()


def command(backend: str, package: Path, name: str) -> List[str]:
    """How a backend serves a package: the native executable is built into build/openapi/."""
    if backend == "interpreter":
        return [*hostcmd.command(FORTIS), "run", str(package), "--format", "json"]
    if backend == "vm":
        return [*hostcmd.command(FORTISC), "vm", str(package)]
    WORK.mkdir(parents=True, exist_ok=True)
    exe = WORK / hostcmd.executable(name)
    exe.unlink(missing_ok=True)
    built = subprocess.run([*hostcmd.command(FORTISC), "build", "--format", "json", "--out", str(exe), str(package)],
                           cwd=ROOT, capture_output=True, text=True, timeout=1800, encoding="utf-8")
    if built.returncode or not exe.is_file():
        raise CheckError(f"native build exit {built.returncode}: {(built.stdout + built.stderr)[-1200:]}")
    return [str(exe)]


def act(step: dict, root: Path, held: Dict[str, sqlite3.Connection]):
    """An action between requests, on the served program's data root: `directory` puts a directory where a file was
    (kept aside), `restore` puts the file back, `sql` runs statements on a SQLite file, `lock` holds a write
    transaction open on one (so the service's writes wait for SQLite's busy timeout and fail) until `unlock`."""
    path = root / step["path"]
    if step["do"] == "lock":
        held[step["path"]] = sqlite3.connect(path, isolation_level=None, timeout=30)
        held[step["path"]].execute("BEGIN IMMEDIATE")
        return
    if step["do"] == "unlock":
        connection = held.pop(step["path"])
        connection.execute("ROLLBACK")
        connection.close()
        return
    aside = path.with_name(path.name + ".aside")
    if step["do"] == "directory":
        path.rename(aside)
        path.mkdir()
    elif step["do"] == "restore":
        path.rmdir()
        aside.rename(path)
    elif step["do"] == "sql":
        with closing(sqlite3.connect(path)) as db, db:
            for statement in step["statements"]:
                db.execute(statement)
    else:
        raise CheckError(f"unknown action {step['do']!r}")


def serve(spec: dict, backend: str, cmd: List[str]) -> List[dict]:
    """Start the service on one backend, take every step, stop it; returns the transcript (one record per request)."""
    upstreams = Upstreams(spec.get("upstreams") or {})
    served = None
    try:
        variables = expand(spec.get("environment") or {}, {}, upstreams.urls)
        files = {relative: ROOT / source for relative, source in (spec.get("files") or {}).items()}
        served, bound = service.started([*hostcmd.deadline("--foreground", "--kill-after=5s", "20m"), *cmd], variables, files)
        hostcmd.watch(served.proc, 1205)
        if not bound:
            out, err = served.output()
            raise CheckError(f"it did not listen: alive={served.proc.poll() is None}; output bytes={len(out) + len(err)}; "
                             f"last lines={(out + err)[-800:]}")
        root = Path(served.tmp.name, "root")
        cookies: Dict[str, str] = {}
        held: Dict[str, sqlite3.Connection] = {}
        transcript = []
        credentials = spec.get("credentials") or {}
        for step in spec["steps"]:
            if "do" in step:
                act(step, root, held)
                continue
            credential = credentials.get(step["credential"]) if step.get("credential") else None
            if step.get("credential") and credential is None:
                raise CheckError(f"no credential {step['credential']!r}")
            headers = expand(merged((credential or {}).get("headers") or {}, step.get("headers") or {}), cookies, upstreams.urls)
            body = step.get("body")
            if body is not None and not isinstance(body, str):
                body = json.dumps(body, ensure_ascii=False)
                headers.setdefault("Content-Type", "application/json")
            body = expand(body, cookies, upstreams.urls)
            path = expand(step["path"], cookies, upstreams.urls)
            answer = send(served.port, step["method"], path, headers, body.encode("utf-8") if body is not None else None)
            for k, v in answer["headers"]:
                if k.lower() == "set-cookie":
                    name, _, rest = v.partition("=")
                    cookies[name.strip()] = rest.split(";")[0]
            transcript.append({"method": step["method"], "path": path, "credential": (credential or {}).get("scheme"),
                               "expect": step.get("status"),
                               "request": {"content_type": request_header(headers, "Content-Type"), "body": body}, **answer})
        for connection in held.values():
            connection.close()
        code = served.stop(30)
        if code != 0:
            out, err = served.output()
            raise CheckError(f"it did not stop with status 0 when asked, but {code}: {(out + err)[-800:]}")
        return transcript
    finally:
        if served is not None:
            served.stop(10)
            served.close()
        upstreams.close()


def generated(package: Path) -> Optional[dict]:
    """The document `fortis openapi` writes for a package, or None when this toolchain has no generator."""
    run = subprocess.run([*hostcmd.command(FORTIS), "openapi", str(package)], cwd=ROOT, capture_output=True, text=True,
                         timeout=600, encoding="utf-8")
    if run.returncode != 0:
        if run.returncode == 2 and run.stdout.startswith("The Fortis command"):      # the usage: no such command
            return None
        raise CheckError(f"fortis openapi {package.relative_to(ROOT).as_posix()}: exit {run.returncode}: {(run.stdout + run.stderr)[-1200:]}")
    return json.loads(run.stdout)


def document_of(spec: dict, name: str) -> Tuple[dict, str]:
    """(the service's document, where it came from): written by `fortis openapi`, or the file the exchange names
    when the toolchain has no generator (a stream's hand-written document, until the generator lands)."""
    package = ROOT / spec["package"]
    found = generated(package)
    if found is not None:
        return found, "fortis openapi"
    if not spec.get("document"):
        raise CheckError(f"{name}: this toolchain has no `fortis openapi`, and the exchange file names no document")
    return json.loads((ROOT / spec["document"]).read_text(encoding="utf-8")), spec["document"]


def factory(schemas: json_schema.Registry, uri: str):
    """A function giving, for a document, a registry of the vendored schemas and that document under `uri`."""
    def make(document):
        found = json_schema.Registry()
        found.resources.update(schemas.resources)
        found.base_of.update(schemas.base_of)
        found.keep.extend(schemas.keep)
        found.add(document, uri, schema=False)
        return found
    return make


def known_result(result: dict, known: Optional[str], backend: str) -> dict:
    """A backend's result where the exchange file lists a known defect for it (`known`, by backend, naming the
    defect): its problems are reported as the defect's and do not fail the check, and a run with none fails, so the
    entry goes when the defect is fixed."""
    if not known:
        return result
    if result["problems"]:
        return dict(result, ok=True, problems=[], known=known, known_problems=result["problems"])
    return dict(result, ok=False, problems=[f"the known defect listed for {backend} no longer shows ({known}): remove it from `known`"])


def check_service(path: Path, backends, schemas) -> dict:
    """One exchange file on each backend: the document's validity, every answer, coverage and the planted faults."""
    name = path.stem
    row = {"service": name, "backends": {}, "problems": [], "faults": []}
    spec = json.loads(path.read_text(encoding="utf-8"))
    document, source = document_of(spec, name)
    row["document"] = source
    row["problems"] += [f"document: {p}" for p in document_problems(schemas, document)[:20]]
    uri = f"urn:fortis:openapi:{name}"
    make = factory(schemas, uri)
    registry_ = make(document)
    schemes = (document.get("components") or {}).get("securitySchemes") or {}
    first = clean = None
    for backend in backends:
        started = time.monotonic()
        known = (spec.get("known") or {}).get(backend)
        try:
            transcript = serve(spec, backend, command(backend, ROOT / spec["package"], f"openapi-{name}"))
        except (CheckError, OSError, http.client.HTTPException, subprocess.TimeoutExpired) as error:
            row["backends"][backend] = known_result({"ok": False, "problems": [f"{type(error).__name__}: {error}"],
                                                     "seconds": round(time.monotonic() - started, 1)}, known, backend)
            continue
        WORK.mkdir(parents=True, exist_ok=True)
        (WORK / f"{name}.{backend}.json").write_text(json.dumps(transcript, indent=1) + "\n", encoding="utf-8", newline="")
        judged = [judge(document, registry_, uri, r, schemes) for r in transcript]
        problems = [p for j in judged for p in j["problems"]]
        problems += coverage_problems(document, judged, spec.get("unreached") or {})
        ops = {j["operation"] for j in judged if j["operation"]}
        responses = {(j["operation"], j["response"]) for j in judged if j["response"]}
        used = {j["credential"] for j in judged if j["credential"] and j["secured"] and 200 <= j["status"] < 300}
        row["backends"][backend] = known_result({"ok": not problems, "problems": problems, "exchanges": len(transcript),
                                                 "operations": len(ops), "responses": len(responses), "schemes": len(used),
                                                 "seconds": round(time.monotonic() - started, 1)}, known, backend)
        first = first or transcript
        clean = clean or (transcript if not problems else None)
    first = clean or first
    if first is not None:
        for fault, caught in planted(document, make, uri, first, schemes):
            row["faults"].append({"fault": fault, "caught": caught})
            if caught is None:
                row["problems"].append(f"planted fault {fault!r} was not caught")
    row["ok"] = not row["problems"] and all(b["ok"] for b in row["backends"].values())
    return row


def main(argv: List[str]) -> int:
    backends = [argv[i + 1] for i, a in enumerate(argv) if a == "--backend"] or list(BACKENDS)
    services = [argv[i + 1] for i, a in enumerate(argv) if a == "--service"]
    report = {"vendored": [], "documents": {}, "services": []}
    try:
        schemas = registry()
    except CheckError as error:
        report["vendored"].append(str(error))
        print(f"FAIL {error}")
        schemas = None
    if schemas is not None:
        for path in sorted(DOCUMENTS.glob("*.json")) + sorted(SAMPLES.glob("*.json")):
            problems = document_problems(schemas, json.loads(path.read_text(encoding="utf-8")))
            report["documents"][path.relative_to(ROOT).as_posix()] = problems
            print(f"{'PASS' if not problems else 'FAIL'} {path.relative_to(ROOT).as_posix()}: "
                  f"{'valid OpenAPI 3.1' if not problems else f'{len(problems)} problems'}")
            for p in problems[:20]:
                print(f"  {p}")
        if "--documents-only" not in argv:
            paths = [p for p in sorted(EXCHANGES.glob("*.json")) if not services or p.stem in services]

            def one(path):
                try:
                    return check_service(path, backends, schemas)
                except (CheckError, ValueError, KeyError) as error:
                    return {"service": path.stem, "ok": False, "problems": [f"{type(error).__name__}: {error}"], "backends": {}, "faults": []}
            # each service on a port and in folders of its own, so they are judged at once (FORTIS_JOBS), in order
            for row in parallel.ordered(one, paths, parallel.jobs(argv)):
                report["services"].append(row)
                for backend, result in row["backends"].items():
                    counts = (f"{result['exchanges']} exchanges, {result['operations']} operations, "
                              f"{result['responses']} responses, {result['schemes']} schemes: " if "exchanges" in result else "")
                    verdict = "FAIL" if not result["ok"] else f"known: {result['known']}" if result.get("known") else "ok"
                    print(f"openapi: {row['service']} on {backend}: {counts}{verdict} ({result['seconds']} s)")
                    for p in result["problems"][:30]:
                        print(f"  {p}")
                    for p in result.get("known_problems", [])[:5]:
                        print(f"  (known) {p[:300]}")
                for fault in row["faults"]:
                    print(f"openapi: {row['service']}: planted fault {fault['fault']!r}: "
                          f"{'caught (' + fault['caught'][:200] + ')' if fault['caught'] else 'NOT CAUGHT'}")
                for p in row["problems"]:
                    print(f"  {p}")
    ok = (schemas is not None and not any(report["documents"].values()) and all(r["ok"] for r in report["services"]))
    if "--json" in argv:
        (ROOT / "build").mkdir(exist_ok=True)
        (ROOT / "build" / "openapi.json").write_text(json.dumps(report, indent=1) + "\n", encoding="utf-8", newline="")
    print(f"openapi: {'PASS' if ok else 'FAIL'} ({len(report['documents'])} documents, {len(report['services'])} services)")
    return 0 if ok else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.setrecursionlimit(10000)
    raise SystemExit(main(sys.argv[1:]))
