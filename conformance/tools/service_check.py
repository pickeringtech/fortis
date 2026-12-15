"""The pinned release service, served for real on every backend (the release check's v0.3 items 2 to 5; X-910).

    python3 -I conformance/tools/service_check.py [--backend interpreter|vm|native] [--json]

`examples/showcase/v0.3.0-orders-service` is one package. showcase_check.py checks it with both checkers and runs its
tests on the interpreter, the VM and natively; those tests start it on the loopback `Network` a test is given. A test
cannot see the bytes its program writes, its exit status or its signals, and holds no `Secret`, so this check serves
the package as an operator does, on each backend: `fortis run`, `fortisc vm`, and the executable `fortisc build`
writes. It gives the service its secrets through the environment, as `main`'s `Config.load` reads them, and judges:

- item 2: the statuses and JSON bodies; 422 problems for a body with a wrong type, an unknown field and a quantity
  over the configured limit; a failure mapped to 404; `/health`, `/ready` and `/metrics`, whose counts match the
  requests sent; the request ID echoed, in the access record and in every record written through `request.log`; a
  burst of concurrent orders against the `Mutex`, which gives exactly one ID per order and the exact count; and
  the shutdown request with a request in flight (its body still arriving), which completes before the process exits
  0: SIGTERM, or on Windows a console Ctrl-Break to the program's own process group (`hostcmd.shutdown`; X-1232);
- item 3: a valid JWT and a valid API key are served; an expired JWT, one signed with another key, one with
  `alg: none`, an HS256 token signed with the RS256 public key, a wrong API key and no credential each get a 401
  problem with `WWW-Authenticate` that names no reason; a valid token without the write scope gets a 403; and the
  same over HTTPS, the service given the test material of tests/fixtures/tls through its `tlsDirectory`, where a
  plain HTTP request gets no answer;
- item 4: the API key (a canary drawn for each run) and the JWT key appear in no byte the program writes: standard
  output, standard error, and every response's headers and body;
- item 5: a missing required key and a refinement violation each stop startup with one report naming the key and
  exit 1, and the port is never bound.

Item 3 also covers an issuer's tokens (X-1417): tests/fixtures/security/issuer_service.ft, served on each backend with a
local issuer on loopback (interpreter/test_issuer.py), is judged by `issuer_tokens`: scopes, the 403 that names them,
tokens refused with 401 (another audience, expired, another issuer, unsigned, HMAC with the published key), a key
rotation, a scoped API key, keys held once the issuer stops, and no token or key in a byte the program writes; and
sign-in (X-1418): tests/fixtures/security/signin_service.ft driven through a sign-in as a browser by `sign_in_flow`.

The tokens and the public key are in the showcase's `checks.json`, signed with throwaway keys whose private halves
were not kept: a valid token expires in 2125. Each problem is printed; the exit status is 1 when any backend has one.
"""
from __future__ import annotations

import concurrent.futures
import http.client
import json
import os
import secrets
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Dict, List, Optional

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "conformance" / "tools"))
import hostcmd  # noqa: E402  (how this host starts the toolchain and asks a served program to stop; D-1794)

SERVICE = ROOT / "examples" / "showcase" / "v0.3.0-orders-service"
ISSUER_SERVICE = ROOT / "tests" / "fixtures" / "security" / "issuer_service.ft"     # an issuer's tokens (X-1417)
SIGNIN_SERVICE = ROOT / "tests" / "fixtures" / "security" / "signin_service.ft"     # sign-in (X-1418)
FORTIS = ROOT / "bin" / "fortis"
FORTISC = ROOT / "compiler" / "target" / "release" / "fortisc"
WORK = ROOT / "build" / "showcase"
TLS = ROOT / "tests" / "fixtures" / "tls"           # test-only material: an authority, and a server's chain and key
BACKENDS = ("interpreter", "vm", "native")
BURST = 40                       # concurrent orders in the burst
REFUSED_TOKENS = ("expired", "otherKey", "algNone", "hs256WithPublicKey")
ATTEMPTS = 5                     # fresh ports tried when the service could not bind the one it was given (D-1041)
PORT_UNAVAILABLE = "runtime.port_unavailable"

# The HTTP harnesses' port rule (D-1041): a port drawn from 20000 to 32767, below the range the system lends outgoing
# connections, and a listener that is the served program's own, as /proc says, so a gate sharing the machine that
# takes the port is never mistaken for the service.
sys.path.insert(0, str(ROOT / "tests" / "python"))
from http_kit.test_backends import free_port, listening as held_by  # noqa: E402


class PortTaken(Exception):
    """The service could not bind the port it was given: another process took it after it was drawn."""


def listening(port: int, pid: Optional[int] = None) -> bool:
    """Whether the service (process `pid`, when given and /proc can say) listens on `port`."""
    if pid is not None:
        held = held_by(pid, port)
        if held is not None:
            return held
    try:
        socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
        return True
    except OSError:
        return False


def command(backend: str, service: Path = SERVICE, name: str = "orders-service") -> List[str]:
    """How the backend serves the package (or module): the native executable is built once per run, into build/showcase."""
    if backend == "interpreter":
        return [sys.executable, "-I", str(FORTIS), "run", str(service), "--format", "json"]
    if backend == "vm":
        return [*hostcmd.command(FORTISC), "vm", str(service)]
    exe = WORK / hostcmd.executable(name)  # by the host's executable name: Windows runs no name without .exe (D-2218)
    if exe.exists():
        exe.unlink()
    WORK.mkdir(parents=True, exist_ok=True)
    built = subprocess.run([*hostcmd.command(FORTISC), "build", "--format", "json", "--out", str(exe), str(service)], cwd=ROOT,
                           capture_output=True, text=True, timeout=1200, encoding="utf-8")
    if built.returncode != 0 or not exe.exists():
        raise RuntimeError(f"native build failed: {(built.stdout + built.stderr)[-600:]}")
    return [str(exe)]


def environment(port: int, variables: Dict[str, str], root: str) -> Dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("APP__") and k != "FORTIS_STAGE"}
    env.update(variables)
    env["APP__PORT"] = str(port)
    env["FORTIS_DEV_ROOT"] = root
    return env


def json_records(text: str) -> List[dict]:
    out = []
    for line in text.splitlines():
        if line.startswith("{"):
            try:
                out.append(json.loads(line))
            except ValueError:
                pass
    return out


class Exchange:
    """One request and its response, with the bytes the response carried."""

    def __init__(self, method: str, target: str, body: Optional[str] = None, headers: Optional[Dict[str, str]] = None):
        self.method, self.target, self.body, self.headers = method, target, body, dict(headers or {})
        self.status = 0
        self.response_headers: Dict[str, str] = {}
        self.text = ""
        self.raw = ""

    def send(self, port: int, tls: Optional[ssl.SSLContext] = None) -> "Exchange":
        c = (http.client.HTTPSConnection("127.0.0.1", port, timeout=30, context=tls) if tls is not None
             else http.client.HTTPConnection("127.0.0.1", port, timeout=30))
        headers = dict(self.headers)
        if self.body is not None:
            headers.setdefault("Content-Type", "application/json")
        c.request(self.method, self.target, body=self.body.encode("utf-8") if self.body is not None else None, headers=headers)
        r = c.getresponse()
        self.status = r.status
        self.response_headers = {k.lower(): v for k, v in r.getheaders()}
        self.text = r.read().decode("utf-8", "replace")
        self.raw = "".join(f"{k}: {v}\n" for k, v in r.getheaders()) + self.text
        c.close()
        return self

    def json(self):
        try:
            return json.loads(self.text)
        except ValueError:
            return None

    def __str__(self):
        return f"{self.method} {self.target} -> {self.status} {self.text[:200]!r}"


class Served:
    """The service running on one backend, on a free loopback port, with its two output streams in files."""

    def __init__(self, cmd: List[str], variables: Dict[str, str], files: Optional[Dict[str, Path]] = None):
        """`files` copies each file into the program's file system, at its relative path, before it starts."""
        self.tmp = tempfile.TemporaryDirectory()
        self.port = free_port()
        self.out_path = os.path.join(self.tmp.name, "stdout.txt")
        self.err_path = os.path.join(self.tmp.name, "stderr.txt")
        self.out_file, self.err_file = open(self.out_path, "w", encoding="utf-8", newline=""), open(self.err_path, "w", encoding="utf-8", newline="")
        root = os.path.join(self.tmp.name, "root")
        os.mkdir(root)
        for relative, source in (files or {}).items():
            os.makedirs(os.path.dirname(os.path.join(root, relative)), exist_ok=True)
            shutil.copyfile(source, os.path.join(root, relative))
        self.proc = subprocess.Popen(cmd, cwd=root, stdout=self.out_file, stderr=self.err_file,
                                     env=environment(self.port, variables, root), **hostcmd.served())
        self.code: Optional[int] = None
        self.took = 0.0

    def wait_bound(self, seconds: float = 120) -> bool:
        """Whether the service listens on its port within `seconds`. Raises PortTaken when it ended because another
        process held the port, so the caller can start it again on a fresh one (D-1041)."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if listening(self.port, self.proc.pid):
                return True
            if self.proc.poll() is not None:
                self.finish(5)
                if any(r.get("code") == PORT_UNAVAILABLE for r in json_records(self.output()[1])):
                    raise PortTaken(self.port)
                return False
            time.sleep(0.05)
        return False

    def stop(self, seconds: float = 60) -> Optional[int]:
        """Ask the service to stop (SIGTERM; Ctrl-Break on Windows) and wait for it."""
        if self.proc.poll() is None:
            hostcmd.shutdown(self.proc)
        return self.finish(seconds)

    def finish(self, seconds: float = 60) -> Optional[int]:
        if self.out_file.closed:
            return self.code
        started = time.monotonic()
        try:
            self.code = self.proc.wait(timeout=seconds)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
            self.code = None
        self.took = time.monotonic() - started
        self.out_file.close()
        self.err_file.close()
        return self.code

    def output(self):
        with open(self.out_path, encoding="utf-8", errors="replace") as f:
            out = f.read()
        with open(self.err_path, encoding="utf-8", errors="replace") as f:
            err = f.read()
        return out, err

    def close(self):
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait()
        for f in (self.out_file, self.err_file):
            if not f.closed:
                f.close()
        self.tmp.cleanup()


def started(cmd: List[str], variables: Dict[str, str], files: Optional[Dict[str, Path]] = None):
    """(the service, whether it listens): started on a fresh port, and again on another when it could not bind the
    one it was given (D-1041). The caller closes the service, and reports what it wrote when it never listened."""
    for attempt in range(ATTEMPTS):
        served = Served(cmd, variables, files)
        try:
            return served, served.wait_bound()
        except PortTaken:
            if attempt == ATTEMPTS - 1:
                return served, False
            served.close()
    raise AssertionError("unreachable")


def startup_failure(cmd: List[str], variables: Dict[str, str], code: str, key: str) -> List[str]:
    """Item 5: startup stops with one report naming the key and exit 1, and the port is never bound."""
    served = Served(cmd, variables)
    try:
        bound = False
        deadline = time.monotonic() + 120
        while served.proc.poll() is None and time.monotonic() < deadline:
            bound = bound or listening(served.port, served.proc.pid)
            time.sleep(0.02)
        status = served.finish(5)
        _, err = served.output()
        reports = [r for r in json_records(err) if r.get("kind") == "runtime-failure"]
        problems = []
        if status != 1:
            problems.append(f"{code}: exit {status}, not 1")
        if bound:
            problems.append(f"{code}: the port was bound")
        if len(reports) != 1 or reports[0].get("code") != code or reports[0].get("payload", {}).get("key") != key:
            problems.append(f"{code}: want one report of {code} naming {key}, got {reports}")
        return problems
    finally:
        served.close()


def held_order(port: int, headers: Dict[str, str], body: str, rid: str, served: Served) -> List[str]:
    """Item 2's in-flight request: its headers and half its body are sent, then the shutdown request (SIGTERM;
    Ctrl-Break on Windows), then the rest. The request completes, the process is still alive while it does, and it
    then exits 0."""
    data = body.encode("utf-8")
    head = (f"POST /orders HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\n"
            f"Content-Length: {len(data)}\r\nX-Request-Id: {rid}\r\n"
            + "".join(f"{k}: {v}\r\n" for k, v in headers.items()) + "\r\n").encode("ascii")
    problems = []
    with socket.create_connection(("127.0.0.1", port), timeout=30) as s:
        s.sendall(head + data[: len(data) // 2])
        time.sleep(0.5)
        hostcmd.shutdown(served.proc)
        time.sleep(0.5)
        if served.proc.poll() is not None:
            problems.append(f"in flight: the process exited ({served.proc.returncode}) before the request completed")
        s.sendall(data[len(data) // 2:])
        reply = b""
        while True:
            chunk = s.recv(65536)
            if not chunk:
                break
            reply += chunk
    status_line = reply.split(b"\r\n", 1)[0].decode("ascii", "replace")
    if " 201 " not in status_line + " ":
        problems.append(f"in flight: the request answered {status_line!r}, not 201")
    return problems


def judge(backend: str, checks: dict) -> List[str]:
    """Every problem the backend has with items 2 to 5."""
    try:
        cmd = command(backend)
    except RuntimeError as e:
        return [str(e)]
    jwt_key = checks["jwtKey"]
    tokens = checks["tokens"]
    api_key = "canary-" + secrets.token_hex(16)
    problems: List[str] = []
    problems += startup_failure(cmd, {"APP__JWT_KEY": jwt_key}, "config.missing", "apiKey")
    problems += startup_failure(cmd, {"APP__JWT_KEY": jwt_key, "APP__API_KEY": api_key, "APP__MAX_QUANTITY": "5000"},
                                "config.invalid", "maxQuantity")
    writer = {"Authorization": "Bearer " + tokens["writer"]}
    reader = {"Authorization": "Bearer " + tokens["reader"]}
    keyed = {"X-Api-Key": api_key}
    served, bound = started(cmd, {"APP__JWT_KEY": jwt_key, "APP__API_KEY": api_key})
    sent: List[Exchange] = []
    try:
        if not bound:
            served.finish(5)
            out, err = served.output()
            return problems + [f"the service never bound its port: {(out + err)[-600:]}"]

        def ask(method, target, body=None, headers=None, rid=None):
            h = dict(headers or {})
            if rid is not None:
                h["X-Request-Id"] = rid
            x = Exchange(method, target, body, h).send(served.port)
            sent.append(x)
            return x

        def expect(x: Exchange, status: int, body=None, code=None):
            answered(problems, x, status, body, code)

        expect(ask("GET", "/health"), 200, "ok")
        expect(ask("GET", "/ready"), 200, "ready")
        placed = ask("POST", "/orders", '{"item":"tea","quantity":12}', writer, rid="order-1")
        expect(placed, 201, {"id": 1, "item": "tea", "quantity": 12, "account": 42})
        if placed.response_headers.get("x-request-id") != "order-1":
            problems.append(f"{placed}: the response does not echo X-Request-Id order-1")
        expect(ask("GET", "/orders/1", None, keyed), 200, {"id": 1, "item": "tea", "quantity": 12, "account": 42})
        expect(ask("GET", "/orders/99", None, reader), 404, code="orders.no_such_order")
        expect(ask("POST", "/orders", '{"item":"tea","quantity":"two"}', writer), 422, code="codec.invalid")
        expect(ask("POST", "/orders", '{"item":"tea","quantity":2,"note":"x"}', writer), 422, code="codec.unknown_field")
        expect(ask("POST", "/orders", '{"item":"tea","quantity":500}', writer), 422, code="orders.too_many")
        # item 3: every refusal is a 401 that names no reason; a token without the scope is a 403
        refusals = [ask("GET", "/orders", None, {"Authorization": "Bearer " + tokens[t]}) for t in REFUSED_TOKENS]
        refusals += [ask("GET", "/orders", None, {"X-Api-Key": "canary-wrong-key"}), ask("GET", "/orders")]
        for x in refusals:
            unauthorised(problems, x)
        expect(ask("POST", "/orders", '{"item":"tea","quantity":2}', reader), 403, code="http.forbidden")
        # item 2: a burst of concurrent orders; the Mutex gives one ID to each and the exact count
        with concurrent.futures.ThreadPoolExecutor(max_workers=16) as pool:
            burst = list(pool.map(lambda i: Exchange("POST", "/orders", '{"item":"coffee","quantity":1}', dict(keyed, **{"X-Request-Id": f"burst-{i}"})).send(served.port), range(BURST)))
        sent += burst
        ids = sorted((x.json() or {}).get("id", 0) for x in burst if x.status == 201)
        if ids != list(range(2, BURST + 2)):
            problems.append(f"burst: want IDs 2..{BURST + 1} once each, got {ids}")
        expect(ask("GET", "/orders", None, reader), 200, {"count": BURST + 1})
        metrics = ask("GET", "/metrics")
        for line in (f'http_requests_total{{method="POST",route="/orders",status="201"}} {BURST + 1}',
                     'http_requests_total{method="POST",route="/orders",status="422"} 3',
                     'http_requests_total{method="GET",route="/orders",status="401"} 6',
                     'http_requests_total{method="POST",route="/orders",status="403"} 1',
                     'http_requests_total{method="GET",route="/orders/{id}",status="404"} 1',
                     'http_request_failures_total{route="/orders/{id}",code="orders.no_such_order"} 1',
                     'order_placed_total{large="true"} 1',
                     f'order_placed_total{{large="false"}} {BURST}'):
            if line not in metrics.text.splitlines():
                problems.append(f"/metrics: no line `{line}`")
        problems += held_order(served.port, keyed, '{"item":"cake","quantity":3}', "held-1", served)
        status = served.finish(60)
        if status != 0:
            problems.append(f"SIGTERM: exit {status}, not 0")
        out, err = served.output()
        records = json_records(err)
        access = [r for r in records if r.get("kind") == "access"]
        ids_seen = {r.get("request") for r in access}
        if len(access) != len(sent) + 1:
            problems.append(f"access records: {len(access)} for {len(sent) + 1} requests")
        if any(not r.get("request") for r in access):
            problems.append("an access record carries no request ID")
        for rid in ["order-1", "held-1"] + [f"burst-{i}" for i in range(BURST)]:
            if rid not in ids_seen:
                problems.append(f"no access record carries the request ID {rid}")
        logs = [r for r in records if r.get("kind") == "log" and r.get("function") == "placeOrder"]
        if len(logs) != BURST + 2:
            problems.append(f"request.log: {len(logs)} `order placed` records for {BURST + 2} orders")
        placed_ids = {r.get("request") for r in access if r.get("route") == "/orders" and r.get("status") == 201}
        for r in logs:
            if r.get("request") not in placed_ids or r.get("route") != "/orders":
                problems.append(f"request.log: a record without its request's ID and route: {r}")
        # item 4: no byte the program wrote holds a secret
        problems += canaries("\n".join([out, err] + [x.raw for x in sent]), api_key, jwt_key)
    finally:
        served.close()
    return problems + https(cmd, checks)


def answered(problems: List[str], x: Exchange, status: int, body=None, code=None):
    """The response has the status, and the JSON body or the problem's code when given."""
    if x.status != status:
        problems.append(f"{x}: want {status}")
        return
    if body is not None and x.json() != body:
        problems.append(f"{x}: want the body {json.dumps(body)}")
    if code is not None:
        problem = x.json() or {}
        if x.response_headers.get("content-type") != "application/problem+json" or problem.get("code") != code:
            problems.append(f"{x}: want a problem with code {code}")


def unauthorised(problems: List[str], x: Exchange):
    """Item 3's refusal: a 401 problem with `WWW-Authenticate` that names no reason."""
    answered(problems, x, 401, code="http.unauthorized")
    if x.response_headers.get("www-authenticate") != "Bearer":
        problems.append(f"{x}: no `WWW-Authenticate: Bearer`")
    if "auth." in x.raw:
        problems.append(f"{x}: the 401 names its reason")


def canaries(written: str, api_key: str, jwt_key: str) -> List[str]:
    """Item 4: neither the API key nor any line of the JWT key is in what the program wrote."""
    problems = []
    if api_key in written:
        problems.append("the API key canary appears in what the program wrote")
    if any(line in written for line in jwt_key.splitlines() if line and not line.startswith("-----")):
        problems.append("the JWT key appears in what the program wrote")
    return problems


def issuer_tokens(backend: str) -> List[str]:
    """Item 3 for an issuer's tokens (Platform 8.2; X-1417): tests/fixtures/security/issuer_service.ft served with a
    local issuer on loopback (interpreter/test_issuer.py, the kit's fixed RS256 test keys), whose metadata and keys it
    fetches at start. A token with the endpoint's scopes is served; one without them is a 403 naming the scope, and its
    record names the endpoint's scopes; a token for another audience, expired, from another issuer, unsigned
    (`alg: none`) or signed by HMAC with the published key is a 401 naming no reason; a token signed with the key the
    issuer rotates to is found; a scoped API key is served and refused by scope; the held keys serve once the issuer
    has stopped; no token or key is in a byte the program writes; and the stop exits 0."""
    import base64
    import hmac as hmac_
    import hashlib
    sys.path.insert(0, str(ROOT))
    from interpreter import test_issuer
    try:
        cmd = command(backend, ISSUER_SERVICE, "issuer-service")
    except RuntimeError as e:
        return [f"issuer: {e}"]
    handle, url = test_issuer.start("RS256", lambda: int(time.time()))
    issuer = test_issuer.running(handle)
    api_key = "canary-" + secrets.token_hex(16)

    def token(**claims) -> str:
        base = {"sub": "7", "aud": "orders", "scope": "orders:read"}
        base.update(claims)
        return issuer.token(json.dumps(base), 3600)

    def forged(alg: str, key: bytes = b"") -> str:
        header = test_issuer.b64u(json.dumps({"alg": alg, "kid": "fortis-test-1", "typ": "JWT"}).encode())
        body = test_issuer.b64u(json.dumps({"iss": url, "sub": "7", "aud": "orders", "scope": "orders:read", "exp": int(time.time()) + 3600}).encode())
        mac = b"" if alg == "none" else hmac_.new(key, f"{header}.{body}".encode(), hashlib.sha256).digest()
        return f"{header}.{body}.{test_issuer.b64u(mac)}"

    problems: List[str] = []
    sent: List[Exchange] = []
    secrets_sent: List[str] = [api_key]
    served, bound = started(cmd, {"APP__ISSUER": url, "APP__API_KEY": api_key})
    try:
        if not bound:
            return [f"issuer: the service never listened: {served.output()[1][-400:]!r}"]

        def send(method: str, target: str, headers: Dict[str, str]) -> Exchange:
            x = Exchange(method, target, None if method == "GET" else "{}", headers).send(served.port)
            sent.append(x)
            return x

        def bearer(t: str) -> Dict[str, str]:
            secrets_sent.append(t)
            return {"Authorization": f"Bearer {t}"}
        reader, writer = token(), token(scope="orders:read orders:write")
        answered(problems, send("GET", "/orders", bearer(reader)), 200, body=7)
        refused = send("POST", "/orders", bearer(reader))
        answered(problems, refused, 403, code="http.forbidden")
        if refused.response_headers.get("www-authenticate") != 'Bearer error="insufficient_scope", scope="orders:write"':
            problems.append(f"{refused}: no `WWW-Authenticate` naming the scope")
        answered(problems, send("POST", "/orders", bearer(writer)), 201, body=7)
        published = base64.urlsafe_b64decode(issuer.key_set()["keys"][0]["n"] + "==")
        for t in (token(aud="billing"), token(exp=int(time.time()) - 3600), token(iss="https://evil.example"),
                  forged("none"), forged("HS256", published)):
            unauthorised(problems, send("GET", "/orders", bearer(t)))
        issuer.rotate()
        answered(problems, send("GET", "/orders", bearer(token(sub="8"))), 200, body=8)
        answered(problems, send("GET", "/orders", {"X-Api-Key": api_key}), 200, body=1)
        answered(problems, send("POST", "/orders", {"X-Api-Key": api_key}), 403, code="http.forbidden")
        test_issuer.stop(handle)
        answered(problems, send("GET", "/orders", bearer(reader)), 200, body=7)
        code = served.stop()
        if code != 0:
            problems.append(f"issuer: the stop exited {code}, not 0")
        out, err = served.output()
        records = json_records(err)
        if not any(r.get("message") == "authorisation refused" and r.get("fields") == {"scopes": "orders:write"} for r in records):
            problems.append("issuer: no `authorisation refused` record naming the endpoint's scopes")
        written = "\n".join([out, err] + [x.raw for x in sent])
        if any(s in written for s in secrets_sent):
            problems.append("issuer: a token or the API key appears in what the program wrote")
    finally:
        served.close()
        test_issuer.stop(handle)
    return [f"issuer: {p}" for p in problems]


def sign_in_flow(backend: str) -> List[str]:
    """Items 3 and 4 for sign-in (Platform 8.4; X-1418): tests/fixtures/security/signin_service.ft served with a local
    issuer on loopback, driven through a sign-in as a browser: `begin` answers 303 to the issuer with the binding
    cookie; the return with that cookie starts a session and goes on to `next`; the same return again, a return with
    another browser's cookie, and a decline are refused (400, 400, 403) with a `sign-in refused` record naming the
    reason; and neither the client secret, the session key, the state, the nonce, the code nor the binding value is in
    a record or a response body the program writes."""
    from urllib.parse import parse_qsl, urlsplit
    sys.path.insert(0, str(ROOT))
    from interpreter import test_issuer
    try:
        cmd = command(backend, SIGNIN_SERVICE, "signin-service")
    except RuntimeError as e:
        return [f"sign-in: {e}"]
    handle, url = test_issuer.start("RS256", lambda: int(time.time()))
    issuer = test_issuer.running(handle)
    client_secret = "canary-client-" + secrets.token_hex(16)
    session_key = "canary-session-" + secrets.token_hex(16)
    problems: List[str] = []
    sent: List[Exchange] = []
    hidden: List[str] = [client_secret, session_key]
    served, bound = started(cmd, {"APP__ISSUER": url, "APP__CLIENT_SECRET": client_secret, "APP__SESSION_KEY": session_key})
    try:
        if not bound:
            return [f"sign-in: the service never listened: {served.output()[1][-400:]!r}"]

        def send(target: str, cookie: Optional[str] = None) -> Exchange:
            x = Exchange("GET", target, None, {"Cookie": cookie} if cookie else {}).send(served.port)
            sent.append(x)
            return x

        def begin(user: Optional[dict]):
            """(the return's target, the binding cookie): `begin`, and the issuer's answer as `user`, or a decline."""
            x = send("/signin?next=%2Fhome")
            location, cookie = x.response_headers.get("location", ""), x.response_headers.get("set-cookie", "")
            if x.status != 303 or not location.startswith(url + "/authorize?") or not cookie.startswith("__Host-fortis-openid="):
                problems.append(f"{x}: want a 303 to the issuer with the binding cookie")
                return None, None
            query = dict(parse_qsl(urlsplit(location).query))
            hidden.extend(query.get(k, "") for k in ("state", "nonce"))
            binding = cookie.split(";", 1)[0]
            hidden.append(binding.split("=", 1)[1])
            with issuer.lock:
                issuer.user, issuer.declines = (json.dumps(user), False) if user is not None else (None, True)
            back = urlsplit(issuer.authorize(urlsplit(location).query))
            hidden.extend(v for k, v in parse_qsl(back.query) if k == "code")
            return back.path + "?" + back.query, binding
        target, binding = begin({"sub": "g-123"})
        if target is not None:
            done = send(target, binding)
            if done.status != 303 or done.response_headers.get("location") != "/home" or not done.response_headers.get("set-cookie", "").startswith("__Host-fortis-session="):
                problems.append(f"{done}: want a 303 to /home with a session")
            answered(problems, send(target, binding), 400)
        target, binding = begin({"sub": "g-124"})
        if target is not None:
            answered(problems, send(target, "__Host-fortis-openid=" + "A" * 43), 400)
        target, binding = begin(None)
        if target is not None:
            answered(problems, send(target, binding), 403)
        code = served.stop()
        if code != 0:
            problems.append(f"the stop exited {code}, not 0")
        out, err = served.output()
        reasons = sorted(r.get("fields", {}).get("reason", "") for r in json_records(err) if r.get("message") == "sign-in refused")
        if reasons != ["auth.cancelled", "auth.state", "auth.state"]:
            problems.append(f"want `sign-in refused` records for auth.cancelled and twice auth.state, got {reasons}")
        written = "\n".join([out, err] + [x.text for x in sent])
        if any(h and h in written for h in hidden):
            problems.append("a secret, a state, a nonce, a code or a binding value appears in what the program wrote")
        if any(client_secret in x.raw or session_key in x.raw for x in sent):
            problems.append("the client secret or the session key appears in a response")
    finally:
        served.close()
        test_issuer.stop(handle)
    return [f"sign-in: {p}" for p in problems]


def https(cmd: List[str], checks: dict) -> List[str]:
    """Item 3 over HTTPS: the service, given the test material of tests/fixtures/tls through `tlsDirectory`, serves
    only HTTPS; a client trusting the test authority is served with a valid JWT and API key and refused as over HTTP,
    and a plain HTTP request gets no answer. That a client refuses a certificate it cannot verify is
    conformance/programs/http_tls_served.ft's, on every backend."""
    jwt_key, tokens = checks["jwtKey"], checks["tokens"]
    api_key = "canary-" + secrets.token_hex(16)
    material = {"tls/server.pem": TLS / "server.pem", "tls/server.key": TLS / "server.key"}
    served, bound = started(cmd, {"APP__JWT_KEY": jwt_key, "APP__API_KEY": api_key, "APP__TLS_DIRECTORY": "tls"}, material)
    trusting = ssl.create_default_context(cafile=str(TLS / "authority.pem"))
    problems: List[str] = []
    sent: List[Exchange] = []
    try:
        if not bound:
            served.finish(5)
            out, err = served.output()
            return [f"https: the service never bound its port: {(out + err)[-600:]}"]

        def ask(method, target, body=None, headers=None):
            x = Exchange(method, target, body, headers).send(served.port, trusting)
            sent.append(x)
            return x

        answered(problems, ask("GET", "/health"), 200, "ok")
        answered(problems, ask("POST", "/orders", '{"item":"tea","quantity":2}', {"Authorization": "Bearer " + tokens["writer"]}),
                 201, {"id": 1, "item": "tea", "quantity": 2, "account": 42})
        answered(problems, ask("GET", "/orders/1", None, {"X-Api-Key": api_key}), 200, {"id": 1, "item": "tea", "quantity": 2, "account": 42})
        for t in REFUSED_TOKENS:
            unauthorised(problems, ask("GET", "/orders", None, {"Authorization": "Bearer " + tokens[t]}))
        unauthorised(problems, ask("GET", "/orders", None, {"X-Api-Key": "canary-wrong-key"}))
        unauthorised(problems, ask("GET", "/orders"))
        answered(problems, ask("POST", "/orders", '{"item":"tea","quantity":2}', {"Authorization": "Bearer " + tokens["reader"]}),
                 403, code="http.forbidden")
        try:
            plain = Exchange("GET", "/health").send(served.port)
            problems.append(f"https: a plain HTTP request was answered: {plain}")
        except (OSError, http.client.HTTPException):
            pass
        status = served.stop(60)
        if status != 0:
            problems.append(f"https: SIGTERM: exit {status}, not 0")
        out, err = served.output()
        problems += [f"https: {p}" for p in canaries("\n".join([out, err] + [x.raw for x in sent]), api_key, jwt_key)]
    except (OSError, http.client.HTTPException) as e:
        problems.append(f"https: {e!r}")
    finally:
        served.close()
    return problems


def main(argv: List[str]) -> int:
    backends = [argv[argv.index("--backend") + 1]] if "--backend" in argv else list(BACKENDS)
    checks = json.loads((SERVICE / "checks.json").read_text(encoding="utf-8"))
    report = {}
    for b in backends:
        started = time.monotonic()
        found = judge(b, checks) + issuer_tokens(b) + sign_in_flow(b)
        report[b] = {"ok": not found, "problems": found, "seconds": round(time.monotonic() - started, 1)}
        print(f"{'PASS' if not found else 'FAIL'} service on {b} ({report[b]['seconds']} s)")
        for p in found:
            print(f"  {p}")
    if "--json" in argv:
        WORK.mkdir(parents=True, exist_ok=True)
        (WORK / "service.json").write_text(json.dumps(report, indent=1) + "\n", encoding="utf-8", newline="")
    return 0 if all(r["ok"] for r in report.values()) else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    raise SystemExit(main(sys.argv[1:]))
