"""The telemetry definition held true (Platform 6.8; PLAT-06-13; PROG-PRD-66; X-1412).

    python3 -I conformance/tools/telemetry_definition_check.py [--backend interpreter|vm|native] [--package NAME]
                                                              [--jobs N] [--json] [--report FILE]

`fortis metrics --definitions` states what a program emits without running it. This check runs the example
services and compares what they emit with that statement, both ways, on the interpreter, the VM and native code:

1. derive each package's definition once (telemetry/definition.py; it does not depend on the backend);
2. serve the package (`fortis run`, `fortisc vm --program`, the executable `fortis build` writes) with the loopback
   OTLP receiver (otlp_check.Receiver), every span sampled, a telemetry policy that permits every observed field (so
   an observed activation's span carries its `observation.<field>` attributes), and its records on standard error;
3. run the package's exercise below: every route, the host's refusals it can reach (an unknown path, a wrong method,
   a bad path, a request without credentials, a forbidden one, a mapped failure, a rate limit) and `/health`,
   `/ready`, `/metrics`;
4. watch it with `fortis metrics DIR --once --format json --url` (the live view, PROG-PRD-67), whose counts must
   equal a scrape taken after it (telemetry/live.py's `once_problems`); on the interpreter, the starter is also
   watched by the refreshing view on a pipe until it writes a snapshot with a window; then scrape `/metrics` once
   more, stop the service with SIGTERM so its spans flush, and read the receiver's spans and the standard error's
   records;
5. compare them with the definition (telemetry/truth.py's `compare`: emitted within defined, and defined within
   emitted for what the exercise reaches), and the three backends with each other: the same families, the same label
   names per family, the same span kinds and names.

A problem names the package, the backend, the signal, the item and the value; the scrape, the spans and the records
are kept under build/telemetry-definition/. Every wait has a deadline. The packages run at once, up to `--jobs`
(else FORTIS_JOBS), each backend of a package after the other, so a native build of one runs beside another's
exchanges. Exit status 1 when anything differs, 2 when a service could not be built or served."""
from __future__ import annotations

import argparse
import http.server
import json
import os
import re
import secrets
import sys
import threading
import time
from dataclasses import dataclass, field
from fractions import Fraction
from pathlib import Path
from typing import Callable, Dict, List, Optional

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(ROOT))
import hostcmd  # noqa: E402
import otlp_check as otlp  # noqa: E402
import parallel  # noqa: E402
import service_check as service  # noqa: E402
from telemetry import definition as D  # noqa: E402
from telemetry import exposition as X  # noqa: E402
from telemetry import live  # noqa: E402
from telemetry import truth  # noqa: E402

FORTIS = ROOT / "bin" / "fortis"
FORTISC = ROOT / "compiler" / "target" / "release" / "fortisc"
WORK = ROOT / "build" / "telemetry-definition"
BACKENDS = ("interpreter", "vm", "native")
SERVED_SECONDS = 300            # a service's whole life, from start to its exit after SIGTERM, the live view's runs included
VIEW_SECONDS = 240              # `fortis metrics --once`: it checks the package before it reads the service
REFRESHING_SECONDS = 240        # the refreshing view's run, until its first snapshot with a window
SERVER = ("SERVER", "{http.request.method} {http.route}")
# checks run against the service after its exercise and before the last scrape, each `hook(port, definition, reached,
# backend)` giving its problems: the live view's `fortis metrics --once --format json --url` run (the design's
# section 4.9, item 4) registers here
AFTER_EXERCISE: List[Callable[[int, dict, dict, str], List[str]]] = []
JSON = {"Content-Type": "application/json"}


class Client:
    """The exercise's view of a served package: each request, with what it answered."""

    def __init__(self, port: int):
        self.port = port
        self.sent: List[service.Exchange] = []
        self.wrong: List[str] = []

    def ask(self, method: str, target: str, body: Optional[str] = None, headers: Optional[Dict[str, str]] = None,
            status: Optional[int] = None) -> service.Exchange:
        x = service.Exchange(method, target, body, headers).send(self.port)
        self.sent.append(x)
        if status is not None and x.status != status:
            self.wrong.append(f"{method} {target}: answered {x.status}, the exercise wants {status}")
        return x

    def refusals(self, known: str, method: str = "DELETE") -> None:
        """The host's refusals every service can reach: an unknown path, a wrong method on a known one, a bad path."""
        self.ask("GET", "/no/such/path", status=404)
        self.ask(method, known, status=405)
        self.ask("GET", "/a/%zz", status=400)
        self.ask("BREW", known)


@dataclass
class Package:
    name: str
    path: Path
    exercise: Callable[[Client, dict], dict]
    variables: Callable[[], Dict[str, str]] = lambda: {}
    files: Dict[str, Path] = field(default_factory=dict)
    upstreams: bool = False
    relay: bool = False             # its mailer submits to a loopback SMTP relay at APP__RELAY (otlp_check.Relay)
    refreshing: bool = False        # also watched by the refreshing view, on the interpreter


def operations(c: Client) -> None:
    c.ask("GET", "/health", status=200)
    c.ask("GET", "/ready", status=200)
    c.ask("GET", "/metrics", status=200)


def reached(families=(), spans=(SERVER,), records=("access",), statements=(), unreached_routes=()) -> dict:
    return {"families": list(families), "spans": [list(s) for s in spans], "records": list(records),
            "statements": [list(s) for s in statements], "unreached_routes": list(unreached_routes)}


# ---- the packages and their exercises ------------------------------------------------------------------------------

ORDERS = ROOT / "examples" / "showcase" / "v0.3.0-orders-service"
PERSISTENT = ROOT / "examples" / "showcase" / "v0.3.1-persistent-orders"
SHOP04 = ROOT / "examples" / "showcase" / "v0.4.0-shop"
SHOP05 = ROOT / "examples" / "showcase" / "v0.5.0-shop"
QUOTES = ROOT / "examples" / "showcase" / "v0.7.0-quotes"
GUESTS = ROOT / "docker" / "example"
STARTER = ROOT / "reference" / "templates" / "web"
RECEIPTS = ROOT / "tests" / "cases" / "telemetry" / "receipts"
JOBS = ROOT / "tests" / "fixtures" / "telemetry" / "jobs-service"


def orders_variables(path: Path) -> Callable[[], Dict[str, str]]:
    def variables():
        checks = json.loads((path / "checks.json").read_text(encoding="utf-8"))
        return {"APP__JWT_KEY": checks["jwtKey"], "APP__API_KEY": "canary-" + secrets.token_hex(8)}
    return variables


def tokens(path: Path) -> Dict[str, str]:
    return json.loads((path / "checks.json").read_text(encoding="utf-8")).get("tokens") or \
        json.loads((ORDERS / "checks.json").read_text(encoding="utf-8"))["tokens"]


def exercise_orders(c: Client, env: dict) -> dict:
    t = tokens(ORDERS)
    writer, reader, keyed = {"Authorization": "Bearer " + t["writer"]}, {"Authorization": "Bearer " + t["reader"]}, {"X-Api-Key": env["APP__API_KEY"]}
    operations(c)
    c.ask("POST", "/orders", '{"item":"tea","quantity":12}', dict(JSON, **writer), status=201)
    c.ask("POST", "/orders", '{"item":"tea","quantity":2}', dict(JSON, **keyed), status=201)
    c.ask("GET", "/orders/1", None, keyed, status=200)
    c.ask("GET", "/orders/99", None, reader, status=404)
    c.ask("POST", "/orders", '{"item":"tea","quantity":"two"}', dict(JSON, **writer), status=422)
    c.ask("POST", "/orders", '{"item":"tea","quantity":2,"note":"x"}', dict(JSON, **writer), status=422)
    c.ask("POST", "/orders", '{"item":"tea","quantity":500}', dict(JSON, **writer), status=422)
    c.ask("GET", "/orders", None, {"Authorization": "Bearer " + t["expired"]}, status=401)
    c.ask("GET", "/orders", status=401)
    c.ask("POST", "/orders", '{"item":"tea","quantity":2}', dict(JSON, **reader), status=403)
    c.ask("GET", "/orders", None, reader, status=200)
    c.refusals("/orders", "DELETE")
    return reached(families=["order_placed_total"], records=("access", "log"),
                   statements=[("placeOrder", "order placed"), ("host", "authentication refused")])


def exercise_persistent(c: Client, env: dict) -> dict:
    t = tokens(ORDERS)
    writer, reader = {"Authorization": "Bearer " + t["writer"]}, {"Authorization": "Bearer " + t["reader"]}
    operations(c)
    c.ask("POST", "/items", '{"name":"tea","stock":100}', dict(JSON, **writer), status=201)
    c.ask("GET", "/items/tea", None, reader, status=200)
    c.ask("GET", "/items/cake", None, reader, status=404)
    c.ask("POST", "/orders", '{"item":"tea","quantity":2}', dict(JSON, **writer), status=201)
    c.ask("POST", "/orders", '{"item":"tea","quantity":500}', dict(JSON, **writer), status=422)
    c.ask("POST", "/orders", '{"item":"cake","quantity":2}', dict(JSON, **writer), status=404)
    c.ask("GET", "/orders/1", None, reader, status=200)
    c.ask("GET", "/orders/99", None, reader, status=404)
    c.ask("GET", "/orders", None, reader, status=200)
    c.ask("GET", "/orders", status=401)
    c.refusals("/orders", "DELETE")
    return reached(families=["order_placed_total", "db_client_operation_duration_seconds"], records=("access", "log"),
                   spans=[SERVER, ("CLIENT", "{db.operation.name} {db.collection.name}")],
                   statements=[("placeOrder", "order placed")])


def csrf_of(text: str) -> str:
    m = re.search(r'name="_csrf" value="([^"]+)"', text)
    return m.group(1) if m else ""


class Browser:
    """A browser's cookies over the exercise's client: each answer's `Set-Cookie` kept, and sent back."""
    FORM = {"Content-Type": "application/x-www-form-urlencoded"}

    def __init__(self, c: Client):
        self.c, self.jar, self.csrf = c, {}, ""

    def send(self, method: str, target: str, body: Optional[str] = None, status: Optional[int] = None) -> service.Exchange:
        headers = dict(self.FORM) if body is not None else {}
        if self.jar:
            headers["Cookie"] = "; ".join(f"{k}={v}" for k, v in self.jar.items())
        if body is not None and "_csrf=" not in body and self.csrf:
            body += f"&_csrf={self.csrf}"
        x = self.c.ask(method, target, body, headers, status)
        self.jar.update(dict(re.findall(r"(?im)^set-cookie: (__Host-fortis-[a-z]+)=([^;\n]*)", x.raw)))
        self.csrf = csrf_of(x.text) or self.csrf
        return x


def exercise_shop(c: Client, env: dict, operations_listed: bool) -> dict:
    if operations_listed:
        operations(c)
    b = Browser(c)
    b.send("GET", "/", status=200)
    b.send("GET", "/signup", status=200)
    b.send("POST", "/signup", "email=truth%40example.com&name=Truth&password=truth-password-1", status=303)
    b.send("GET", "/orders", status=200)
    b.send("POST", "/orders", "product=Tea&quantity=2", status=303)
    b.send("GET", "/orders", status=200)
    b.send("POST", "/logout", "", status=303)
    b.send("GET", "/login", status=200)
    b.send("POST", "/login", "email=truth%40example.com&password=truth-password-1", status=303)
    c.ask("GET", "/orders", status=303)
    c.ask("POST", "/orders", "product=Tea&quantity=2", Browser.FORM, status=401)
    out = reached(families=["db_client_operation_duration_seconds"] if operations_listed else [],
                  spans=[SERVER, ("CLIENT", "{db.operation.name} {db.collection.name}")], records=("access",))
    if operations_listed:
        stranger = Browser(c)
        stranger.send("GET", "/login", status=200)
        for _ in range(6):
            stranger.send("POST", "/login", "email=nobody%40example.com&password=wrong")
        out["families"].append("sign_in_attempt_total")
        out["spans"].append(["INTERNAL", "showcase.shop.main.Store.noteSignIn"])
        out["records"] += ["observation-frame", "observation-event"]
    c.refusals("/orders", "DELETE")
    return out


def exercise_quotes(c: Client, env: dict) -> dict:
    operations(c)
    c.ask("GET", "/quotes/plain", status=200)
    c.ask("GET", "/requests", status=200)
    c.refusals("/requests", "POST")
    return reached(families=["http_client_request_duration_seconds"], spans=[SERVER, ("CLIENT", "{http.request.method}")])


def exercise_guests(c: Client, env: dict) -> dict:
    operations(c)
    c.ask("POST", "/entries", '{"name":"Ada","message":"Hello"}', JSON, status=200)
    c.ask("POST", "/entries", '{"name":"","message":"Hello"}', JSON, status=422)
    c.ask("GET", "/entries", status=200)
    c.refusals("/entries", "DELETE")
    return reached(families=["db_client_operation_duration_seconds"], spans=[SERVER, ("CLIENT", "{db.operation.name} {db.collection.name}")])


def exercise_starter(c: Client, env: dict) -> dict:
    operations(c)
    c.ask("POST", "/notes", '{"text":"Buy milk"}', JSON, status=201)
    c.ask("GET", "/notes/1", status=200)
    c.ask("GET", "/notes/7", status=404)
    c.ask("POST", "/notes", '{"text":7}', JSON, status=422)
    c.refusals("/notes", "DELETE")
    return reached()


def exercise_receipts(c: Client, env: dict) -> dict:
    """A receipt sent, one the relay refuses for good (502) and one to no address (422, before anything is sent): the
    mail family's `sent` and `rejected` outcomes and a `mail send` span for each send (X-1419)."""
    operations(c)
    c.ask("POST", "/receipts", '{"email":"ada@example.com","order":1}', JSON, status=202)
    c.ask("POST", "/receipts", '{"email":"refused@example.com","order":2}', JSON, status=502)
    c.ask("POST", "/receipts", '{"email":"ada","order":3}', JSON, status=422)
    c.refusals("/receipts", "DELETE")
    return reached(families=["mail_send_duration_seconds"], spans=[SERVER, ("CLIENT", "mail send")])
def job_counts(c: Client) -> Dict[tuple, float]:
    """`job_runs_total`'s series of a scrape, by (name, outcome)."""
    x = service.Exchange("GET", "/metrics").send(c.port)
    if x.status != 200:
        return {}
    fam = X.read(x.text).family("job_runs_total")
    return {(s.label("name"), s.label("outcome")): s.number() for s in (fam.samples if fam is not None else [])}


def exercise_jobs(c: Client, env: dict) -> dict:
    """An order whose receipt is sent and one whose receipt is refused, to retry an hour later, and the schedule that
    runs every second (Platform 5.5; X-1410). The jobs run on the host's own workers, so the exercise waits for their
    counts in `/metrics`, under a deadline; the stop that follows drops the waiting retry."""
    operations(c)
    c.ask("POST", "/orders", '{"order":3}', JSON, status=201)
    c.ask("POST", "/orders", '{"order":7}', JSON, status=201)
    c.ask("POST", "/orders", '{"order":"x"}', JSON, status=422)
    receipt, tick = "telemetry.jobs.main.Shop.sendReceipt", "telemetry.jobs.main.Shop.tick"
    until = time.monotonic() + 60
    while True:
        counts = job_counts(c)
        if counts.get((receipt, "succeeded"), 0) >= 1 and counts.get((receipt, "retrying"), 0) >= 1 and counts.get((tick, "succeeded"), 0) >= 1:
            break
        if time.monotonic() > until:
            c.wrong.append(f"the jobs' runs were not counted within 60 s: {sorted(counts.items())}")
            break
        time.sleep(0.05)
    c.refusals("/orders", "DELETE")
    return reached(families=[f[0] for f in D.M.JOBS], spans=[SERVER, ("INTERNAL", "job {fortis.job.name}")], records=("access", "job", "log"),
                   statements=[("sendReceipt", "sending receipt"), ("host", "waiting runs dropped at shutdown")])


def shop_files(path: Path) -> Dict[str, Path]:
    return {"migrations/" + f.name: f for f in sorted((path / "migrations").glob("*.sql"))}


SHOP_KEY = {"APP__SESSION_KEY": "TRUTH_SESSION_KEY_0123456789abcdef0123456789abcdef", "FORTIS_STAGE": "production"}
PACKAGES = [
    Package("orders", ORDERS, exercise_orders, orders_variables(ORDERS)),
    Package("persistent-orders", PERSISTENT, exercise_persistent, orders_variables(PERSISTENT)),
    Package("shop04", SHOP04, lambda c, env: exercise_shop(c, env, False), lambda: dict(SHOP_KEY), shop_files(SHOP04)),
    Package("shop05", SHOP05, lambda c, env: exercise_shop(c, env, True), lambda: dict(SHOP_KEY), shop_files(SHOP05)),
    Package("quotes", QUOTES, exercise_quotes, upstreams=True),
    Package("guests", GUESTS, exercise_guests),
    Package("starter", STARTER, exercise_starter, refreshing=True),
    Package("receipts", RECEIPTS, exercise_receipts, relay=True),
    Package("jobs", JOBS, exercise_jobs),
]


# ---- serving -------------------------------------------------------------------------------------------------------

class Upstreams:
    """Two loopback quote servers, as the quotes showcase's check.py starts them."""

    def __init__(self):
        class Quote(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                body = self.server.quote.encode()
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *args):
                pass
        self.servers = []
        for quote in ("north 17", "south 19"):
            s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Quote)
            s.daemon_threads = True
            s.quote = quote
            threading.Thread(target=s.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()
            self.servers.append(s)

    def variables(self) -> Dict[str, str]:
        north, south = (s.server_address[1] for s in self.servers)
        return {"APP__NORTH": f"http://127.0.0.1:{north}", "APP__SOUTH": f"http://127.0.0.1:{south}"}

    def close(self):
        for s in self.servers:
            s.shutdown()
            s.server_close()


def policy(package: Package, work: Path) -> str:
    """A telemetry policy that permits every field of every observation schema the package declares, so each observed
    activation's span carries its `observation.<field>` attributes; its channel is the pipeline's, beside the run.
    Empty when the package declares none."""
    program = D.load(str(package.path))
    lines = []
    for d in program.of_kind("observation"):
        for name, type_ in D.observation_fields(d):
            lines.append(f"field {d.name} {D.observation_version(d)} {name} permit {type_}")
    if not lines:
        return ""
    path = work / "policy.txt"
    path.write_text("fortis-telemetry-policy 1\nchannel " + str(work / "channel.jsonl") + "\nkey reference " + "01" * 32 +
                    "\nproducer " + "02" * 16 + "\n" + "\n".join(lines) + "\n", encoding="utf-8", newline="")
    return str(path)


def command(backend: str, package: Package, work: Path) -> List[str]:
    if backend == "interpreter":
        return [*hostcmd.command(FORTIS), "run", str(package.path), "--format", "json"]
    if backend == "vm":
        return [*hostcmd.command(FORTISC), "vm", "--program", "--format", "json", str(package.path)]
    exe = work / hostcmd.executable(package.name)
    code, output = otlp.run_command([*hostcmd.command(FORTIS), "build", "--out", str(exe), str(package.path)], os.environ.copy(),
                                    work / "build.log", 1200)
    if code or not exe.exists():
        raise RuntimeError(f"the native build failed (exit {code}): {output[-600:]}")
    return [str(exe)]


def serve(backend: str, package: Package, definition: dict) -> dict:
    """One run of `package` on `backend`: {"problems", "observed", "reached", "fatal"}."""
    work = WORK / package.name / backend
    work.mkdir(parents=True, exist_ok=True)
    out = {"problems": [], "observed": None, "reached": None, "fatal": False}
    try:
        cmd = command(backend, package, work)
    except (RuntimeError, OSError) as error:
        out["problems"].append(f"build: {error}")
        out["fatal"] = True
        return out
    receiver = otlp.Receiver()
    upstreams = Upstreams() if package.upstreams else None
    relay = otlp.Relay() if package.relay else None
    served = None
    try:
        name = f"truth-{package.name}"
        variables = dict(package.variables())
        variables.update({"OTEL_EXPORTER_OTLP_ENDPOINT": f"http://127.0.0.1:{receiver.server.server_port}", "OTEL_TRACES_SAMPLER": "always_on",
                          "OTEL_SERVICE_NAME": name, "OTEL_EXPORTER_OTLP_HEADERS": "x-private=OTLP_PRIVATE_SECRET",
                          "OTEL_EXPORTER_OTLP_TIMEOUT": "2000"})
        variables["FORTIS_TELEMETRY"] = policy(package, work)
        for key in ("OTEL_SDK_DISABLED", "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", "FORTIS_METRICS_FILE"):
            variables.setdefault(key, "")
        if upstreams is not None:
            variables.update(upstreams.variables())
        if relay is not None:
            variables["APP__RELAY"] = str(relay.port)
        served, bound = service.started([*hostcmd.deadline("--foreground", f"{SERVED_SECONDS}s"), *cmd], variables, package.files)
        hostcmd.watch(served.proc, SERVED_SECONDS)
        if not bound:
            o, e = served.output()
            out["problems"].append(f"serve: it did not bind; alive={served.proc.poll() is None}; output bytes={len(o) + len(e)}; last lines={(o + e)[-600:]}")
            out["fatal"] = True
            return out
        client = Client(served.port)
        exercised = package.exercise(client, variables)
        for hook in AFTER_EXERCISE:
            out["problems"] += [f"after the exercise: {p}" for p in hook(served.port, definition, exercised, backend)]
        scrape = service.Exchange("GET", "/metrics").send(served.port)
        metrics = scrape.text if scrape.status == 200 else None
        code = served.stop(30)
        if code != 0:
            out["problems"].append(f"stop: SIGTERM ended it with {code}, not 0")
        o, e = served.output()
        records = service.json_records(e)
        spans = receiver.spans()
        resources = [r.get("resource", {}).get("attributes", []) for b in receiver.batches for r in b.get("resourceSpans", [])]
        out["problems"] += [f"exercise: {w}" for w in client.wrong] + [f"receiver: {w}" for w in receiver.errors]
        out["observed"] = {"metrics": metrics, "spans": spans, "resources": resources, "records": records, "service_name": name}
        out["reached"] = exercised
        (work / "metrics.txt").write_text(metrics or "", encoding="utf-8", newline="")
        (work / "spans.json").write_text(json.dumps(spans, indent=1), encoding="utf-8", newline="")
        (work / "stderr.txt").write_text(e, encoding="utf-8", newline="")
        out["problems"] += truth.compare(definition, out["observed"], exercised)
    except (OSError, RuntimeError, ValueError) as error:
        out["problems"].append(f"serve: {type(error).__name__}: {error}")
        out["fatal"] = True
    finally:
        if served is not None:
            served.stop(15)
            served.close()
        receiver.close()
        if upstreams is not None:
            upstreams.close()
        if relay is not None:
            relay.close()
    return out


# ---- the live view, after each exercise (PROG-PRD-67) ----------------------------------------------------------------

def view_environment() -> Dict[str, str]:
    """The live view's environment: this one's, without a setting that would point it elsewhere or colour it."""
    return {k: v for k, v in os.environ.items() if not k.startswith(("APP__", "FORTIS_DEV_ROOT", "NO_COLOR", "FORTIS_STAGE"))}


def package_of(definition: dict) -> Optional[Package]:
    """The example package a definition was derived from, by its manifest's name and version."""
    import project
    pkg = definition["package"]
    for p in PACKAGES:
        manifest = project.read_manifest(str(p.path / "project.yaml"))
        if (manifest["name"], manifest.get("version")) == (pkg["name"], pkg.get("version")):
            return p
    return None


def watched(port: int, definition: dict, reached: dict, backend: str) -> List[str]:
    """The live view's end-to-end runs against a served example (the design's section 4.9, items 4 and 5)."""
    package = package_of(definition)
    if package is None or definition["endpoints"].get("metrics") is None:
        return []
    work = WORK / package.name / backend
    problems = [f"metrics --once: {p}" for p in watched_once(package, port, work)]
    if package.refreshing and backend == "interpreter":
        problems += [f"metrics: {p}" for p in watched_refreshing(package, port, work)]
    return problems


def watched_once(package: Package, port: int, work: Path) -> List[str]:
    """`fortis metrics DIR --once --format json --url` against the served package after its exercise, its snapshot
    judged against a scrape taken after it: counts only, and an empty drift."""
    command = [*hostcmd.command(FORTIS), "metrics", str(package.path), "--once", "--format", "json", "--url", f"http://127.0.0.1:{port}"]
    code, output = otlp.run_command(command, view_environment(), work / "metrics-once.log", VIEW_SECONDS)
    snaps = [json.loads(line) for line in output.splitlines() if line.startswith('{"') and '"kind":"metrics-snapshot"' in line]
    if code != 0 or len(snaps) != 1:
        return [f"exit {code} with {len(snaps)} snapshots; last lines={output[-600:]!r}"]
    later = service.Exchange("GET", "/metrics").send(port)
    (work / "metrics-once.json").write_text(json.dumps(snaps[0], indent=1) + "\n", encoding="utf-8", newline="")
    return live.once_problems(snaps[0], later.text)


def watched_refreshing(package: Package, port: int, work: Path) -> List[str]:
    """The refreshing view, once, on a pipe: `fortis metrics DIR --interval 1 --url` while requests arrive, until it
    writes a snapshot with a window, then stopped by its PID. Only what a loaded machine cannot falsify is asserted:
    the window is longer than nothing, no rate is negative, and no since-start count fell. On the deadline it reports
    whether the view is alive, how many lines it wrote and the last of them."""
    import queue
    import subprocess
    command = [*hostcmd.command(FORTIS), "metrics", str(package.path), "--interval", "1", "--url", f"http://127.0.0.1:{port}"]
    view = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8", cwd=ROOT,
                            env=view_environment())
    lines: "queue.Queue[str]" = queue.Queue()
    threading.Thread(target=lambda: [lines.put(line) for line in view.stdout], daemon=True).start()
    stop = threading.Event()

    def traffic():
        while not stop.wait(0.3):
            try:
                service.Exchange("GET", "/notes/1").send(port)
            except OSError:
                pass
    threading.Thread(target=traffic, daemon=True).start()
    read, first, last = [], None, None
    deadline = time.monotonic() + REFRESHING_SECONDS
    try:
        while time.monotonic() < deadline:
            try:
                line = lines.get(timeout=max(0.1, deadline - time.monotonic()))
            except queue.Empty:
                break
            read.append(line)
            snap = json.loads(line)
            if not snap["up"]:
                continue
            first = first or snap
            if snap["window"] is not None:
                last = snap
                break
    finally:
        stop.set()
        alive = view.poll() is None
        view.terminate()
        try:
            view.wait(30)
        except subprocess.TimeoutExpired:
            view.kill()
            view.wait(30)
        (work / "metrics-refreshing.jsonl").write_text("".join(read), encoding="utf-8", newline="")
    if last is None:
        return [f"no snapshot with a window within {REFRESHING_SECONDS} s; the view alive={alive}; {len(read)} lines; "
                f"last={read[-1][:600] if read else None!r}; standard error={view.stderr.read()[-600:]!r}"]
    problems = []
    if Fraction(last["window"]["seconds"]) <= 0:
        problems.append(f"a window of {last['window']['seconds']} s")
    rates = [r["now"]["per_second"] for r in last["routes"] if "now" in r] + [f["now"]["per_second"] for f in last["failures"] if "now" in f]
    if any(Fraction(x) < 0 for x in rates):
        problems.append(f"a negative rate among {rates}")
    before = {(r["method"], r["route"]): r["since_start"]["requests"] for r in first["routes"]}
    after = {(r["method"], r["route"]): r["since_start"]["requests"] for r in last["routes"]}
    if any(after.get(k, 0) < n for k, n in before.items()):
        problems.append(f"a since-start count fell: {before} then {after}")
    return problems


AFTER_EXERCISE.append(watched)


def shape(observed: dict) -> dict:
    """What the backends must agree on: each family's label names, the spans' kinds and names, the record kinds."""
    families = {}
    if observed.get("metrics"):
        for fam in X.read(observed["metrics"]).families:
            families[fam.name] = sorted({tuple(sorted(k for k, _ in s.labels)) for s in fam.samples})
    spans = sorted({(truth.KINDS.get(s.get("kind"), "?"), s.get("name")) for s in observed.get("spans", [])})
    return {"families": families, "spans": spans, "records": sorted({r.get("kind") for r in observed.get("records", [])})}


def agreement(package: str, runs: Dict[str, dict]) -> List[str]:
    shapes = {b: shape(r["observed"]) for b, r in runs.items() if r.get("observed")}
    if len(shapes) < 2:
        return []
    first, base = next(iter(shapes.items()))
    out = []
    for backend, s in shapes.items():
        for part in ("families", "spans", "records"):
            if s[part] != base[part]:
                out.append(f"{package}: {first} and {backend} disagree on the {part}: {base[part]} against {s[part]}")
    return out


def judge(package: Package, backends) -> dict:
    from interpreter.tracing import sdk_version
    started = time.monotonic()
    try:
        definition = D.derive(str(package.path), sdk_version())
    except Exception as error:  # noqa: BLE001  (a derivation that fails is this package's problem, reported)
        return {"package": package.name, "problems": [f"{package.name}: derive: {type(error).__name__}: {error}"], "fatal": True, "seconds": 0}
    (WORK / package.name).mkdir(parents=True, exist_ok=True)
    (WORK / package.name / "definition.json").write_text(D.dumps(definition), encoding="utf-8", newline="")
    runs, problems, fatal = {}, [], False
    for backend in backends:
        run = serve(backend, package, definition)
        runs[backend] = run
        problems += [f"{package.name} {backend}: {p}" for p in run["problems"]]
        fatal = fatal or run["fatal"]
    problems += agreement(package.name, runs)
    return {"package": package.name, "problems": problems, "fatal": fatal, "seconds": round(time.monotonic() - started, 1)}


def main(argv: List[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--backend", choices=BACKENDS, action="append")
    ap.add_argument("--package", choices=[p.name for p in PACKAGES], action="append")
    ap.add_argument("--jobs", type=int, default=None)
    ap.add_argument("--json", action="store_true", help="the report as one JSON object on standard output, after the lines")
    ap.add_argument("--report", metavar="FILE", help="the report as JSON, written to FILE")
    args = ap.parse_args(argv)
    backends = args.backend or list(BACKENDS)
    packages = [p for p in PACKAGES if not args.package or p.name in args.package]
    jobs = args.jobs or parallel.jobs([], default=2)
    WORK.mkdir(parents=True, exist_ok=True)
    results = list(parallel.ordered(lambda p: judge(p, backends), packages, jobs))
    problems = [p for r in results for p in r["problems"]]
    for r in results:
        print(f"{r['package']}: {'PASS' if not r['problems'] else 'FAIL'} ({r['seconds']} s)")
        for p in r["problems"]:
            print("  " + p)
    report = {"step": "telemetry", "backends": backends, "results": results, "problems": len(problems)}
    if args.report:
        Path(args.report).write_text(json.dumps(report, indent=1) + "\n", encoding="utf-8", newline="")
    if args.json:
        print(json.dumps(report))
    verdict = "PASS" if not problems else "FAIL"
    print(f"telemetry definition: {verdict}: {len(packages)} packages on {', '.join(backends)}; {len(problems)} problems")
    if any(r["fatal"] for r in results):
        return 2
    return 1 if problems else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
