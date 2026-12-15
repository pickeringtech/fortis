"""The in-process metric registry (v0.3 R10, R12; X-908), as fortis-runtime's `metrics.rs` implements it for the VM
and native code, byte for byte; tests/cases/telemetry/metrics.json is the arbiter.

It counts each `record` of a counted schema, an `observation` whose fields all have finite domains, under its
labels, and keeps the host's standard request metrics, which the server feeds: requests by method, route template
and status; a latency histogram with fixed buckets; requests in flight by route; failures by route and failure
code. `exposition()` renders everything in the Prometheus text format (0.0.4), in one fixed order, for `/metrics`;
the development adapters also write it to the file FORTIS_METRICS_FILE names when the program ends."""
from __future__ import annotations

import threading
import time
from typing import Dict, List, Optional, Tuple

# the latency buckets' upper bounds, as Prometheus writes them and in nanoseconds
BUCKETS: List[Tuple[str, int]] = [("0.005", 5_000_000), ("0.01", 10_000_000), ("0.025", 25_000_000), ("0.05", 50_000_000),
                                  ("0.1", 100_000_000), ("0.25", 250_000_000), ("0.5", 500_000_000), ("1", 1_000_000_000),
                                  ("2.5", 2_500_000_000), ("5", 5_000_000_000), ("10", 10_000_000_000)]
CLIENT_BUCKETS = [("0.001", 1_000_000), ("0.005", 5_000_000), ("0.01", 10_000_000), ("0.05", 50_000_000),
                  ("0.1", 100_000_000), ("0.5", 500_000_000), ("1", 1_000_000_000),
                  ("5", 5_000_000_000), ("10", 10_000_000_000)]
CLIENT_FAMILIES = [
    ("db_client_operation_duration_seconds", "Time for a database operation, by system, operation and collection.",
     ("system", "operation", "collection")),
    ("http_client_request_duration_seconds", "Time for an HTTP client request, by method, server address and status.",
     ("method", "server_address", "status")),
]
# the HTTP client's connections (Platform 4.6.1, 6.6; X-1420), after the client's histogram
CONNECTION_FAMILIES = [
    ("http_client_open_connections", "gauge", "Connections the HTTP client holds open, by server address and state."),
    ("http_client_connections_opened_total", "counter", "Connections the HTTP client opened, by server address."),
]
# the mail kit's family, after the client families (Platform 4.7, 6.6; X-1419)
MAIL_FAMILY = ("mail_send_duration_seconds", "Time to send a message, by mail server and outcome.", ("server_address", "outcome"))
HTTP = [
    ("http_requests_total", "counter", "Requests answered, by method, route template and status."),
    ("http_request_duration_seconds", "histogram", "Time to answer a request, by method and route template."),
    ("http_requests_in_flight", "gauge", "Requests being answered, by route template."),
    ("http_request_failures_total", "counter", "Requests that failed, by route template and failure code."),
]
# the families of the jobs and schedules a head lists (Platform 5.5, 6.6; X-1410), after HTTP's and only when it lists
# some, so an exposition without jobs is unchanged byte for byte; each series is labelled `name`, the job's
# module-qualified name (Prometheus gives every scraped series a `job` label of its own)
JOBS = [
    ("job_runs_total", "counter", "Runs of jobs and schedules ended, by job name and outcome."),
    ("job_run_duration_seconds", "histogram", "Time a run of a job or schedule took, by job name."),
    ("jobs_waiting", "gauge", "Runs waiting, queued or to retry, by job name."),
    ("jobs_running", "gauge", "Runs running, by job name."),
]
JOB_OUTCOMES = ("succeeded", "retrying", "failed", "skipped")
# the two gauges that end every exposition the host serves at `/metrics` (Platform 6.6; X-1412), as fortis-runtime's
READY_HELP = "1 when the service is serving and every readiness check passes, else 0."
START_HELP = "The time the process started, in seconds since the Unix epoch."
STARTED_NS = time.time_ns()      # when the process started: this module is loaded before the program runs
# the methods a request is counted under by name (D-1110, X-946): those the kit routes, with HEAD and OPTIONS
METHODS = ("GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS")


def method_label(method: str) -> str:
    """A request's `method` label: its method when it is one of `METHODS`, else `other`, so that a client cannot add
    series without bound by writing ever new methods (PLAT-08-04; R12's bounded labels)."""
    return method if method in METHODS else "other"


def snake(name: str) -> str:
    """`OrderPlaced` -> `order_placed`, `customerTier` -> `customer_tier`: an underscore before each capital that
    follows a lower-case letter or a digit, then lower case (as the configuration keys, X-905)."""
    out = []
    for i, c in enumerate(name):
        if "A" <= c <= "Z" and i > 0 and ("a" <= name[i - 1] <= "z" or "0" <= name[i - 1] <= "9"):
            out.append("_")
        out.append(c.lower() if "A" <= c <= "Z" else c)
    return "".join(out)


def escape(value: str) -> str:
    """A label value in the text format: backslash, double quote and line feed escaped."""
    return value.replace("\\", "\\\\").replace("\"", "\\\"").replace("\n", "\\n")


def seconds(ns: int) -> str:
    """A whole number of nanoseconds as decimal seconds, exactly: 12000000 -> 0.012, 3000000000 -> 3."""
    whole, frac = divmod(ns, 1_000_000_000)
    return str(whole) if frac == 0 else f"{whole}.{frac:09d}".rstrip("0")


def gauges(ready: bool, started_ns: int) -> str:
    """`service_ready`, 1 when the host is serving and every readiness check passes as `/ready` evaluates them when the
    scrape is answered, and `process_start_time_seconds`, to the millisecond: the end of a served exposition (X-1412)."""
    return (f"# HELP service_ready {READY_HELP}\n# TYPE service_ready gauge\nservice_ready {1 if ready else 0}\n"
            f"# HELP process_start_time_seconds {START_HELP}\n# TYPE process_start_time_seconds gauge\n"
            f"process_start_time_seconds {seconds(started_ns - started_ns % 1_000_000)}\n")


def labels(pairs: List[Tuple[str, str]]) -> str:
    return "{" + ",".join(f'{k}="{escape(v)}"' for k, v in pairs) + "}" if pairs else ""


class Registry:
    def __init__(self):
        self.lock = threading.Lock()
        self.counters: Dict[str, Tuple[List[str], Dict[Tuple[str, ...], int]]] = {}
        self.requests: Dict[Tuple[str, str, str], int] = {}
        self.durations: Dict[Tuple[str, str], List[int]] = {}      # [bucket counts..., count, sum ns]
        self.in_flight: Dict[str, int] = {}
        self.failures: Dict[Tuple[str, str], int] = {}
        self.database: Dict[Tuple[str, ...], List[int]] = {}
        self.client: Dict[Tuple[str, ...], List[int]] = {}
        self.server_addresses: set[str] = set()
        self.connections: Dict[str, List[int]] = {}       # server address -> [active, idle]
        self.opened: Dict[str, int] = {}
        self.mail: Dict[Tuple[str, ...], List[int]] = {}
        self.mail_servers: set[str] = set()
        self.tracing = False
        self.dropped = 0
        self.jobs: Optional[Dict[str, dict]] = None      # by job name: runs by outcome, durations, waiting, running
        self.started_ns = STARTED_NS      # when its process started, which a served `/metrics` ends with (X-1412)

    def reset(self):
        """Empty, as a test activation starts it (LR 14's fresh state; D-1060, X-947), and as fortis-runtime's `reset`."""
        with self.lock:
            self.counters, self.requests, self.durations, self.in_flight, self.failures = {}, {}, {}, {}, {}
            self.database, self.client = {}, {}
            self.server_addresses.clear()
            self.connections, self.opened = {}, {}
            self.mail = {}
            self.mail_servers.clear()
            self.tracing = False
            self.dropped = 0
            self.jobs = None

    def set_jobs(self, names: List[str]):
        """The jobs and schedules a started head lists: their families appear, every series at zero (X-1410)."""
        with self.lock:
            self.jobs = {n: {"runs": {o: 0 for o in JOB_OUTCOMES}, "durations": [0] * (len(BUCKETS) + 2), "waiting": 0, "running": 0} for n in names}

    def job_ended(self, name: str, outcome: str, duration_ns: Optional[int] = None):
        """A run's attempt ended, or an occurrence was skipped (`duration_ns` None)."""
        with self.lock:
            j = (self.jobs or {}).get(name)
            if j is None:
                return
            j["runs"][outcome] = j["runs"].get(outcome, 0) + 1
            if duration_ns is not None:
                h = j["durations"]
                for i, (_, bound) in enumerate(BUCKETS):
                    if duration_ns <= bound:
                        h[i] += 1
                h[-2] += 1
                h[-1] += max(0, duration_ns)

    def job_gauges(self, name: str, waiting: int, running: int):
        with self.lock:
            j = (self.jobs or {}).get(name)
            if j is not None:
                j["waiting"], j["running"] = waiting, running

    def count(self, schema: str, fields: List[Tuple[str, str]]):
        """One `record` of a counted schema: its fields, in declaration order, with their label texts."""
        name = snake(schema) + "_total"
        with self.lock:
            names, series = self.counters.setdefault(name, ([snake(k) for k, _ in fields], {}))
            key = tuple(v for _, v in fields)
            series[key] = series.get(key, 0) + 1

    def request_started(self, route: str):
        with self.lock:
            self.in_flight[route] = self.in_flight.get(route, 0) + 1

    def request_finished(self, method: str, route: str, status: int, duration_ns: int, failure: Optional[str] = None):
        method = method_label(method)
        with self.lock:
            self.in_flight[route] = max(0, self.in_flight.get(route, 0) - 1)
            key = (method, route, str(status))
            self.requests[key] = self.requests.get(key, 0) + 1
            h = self.durations.setdefault((method, route), [0] * (len(BUCKETS) + 2))
            for i, (_, bound) in enumerate(BUCKETS):
                if duration_ns <= bound:
                    h[i] += 1
            h[-2] += 1
            h[-1] += max(0, duration_ns)
            if failure is not None:
                fk = (route, failure)
                self.failures[fk] = self.failures.get(fk, 0) + 1

    @staticmethod
    def _observe(series, key, duration_ns):
        h = series.setdefault(key, [0] * (len(CLIENT_BUCKETS) + 2))
        for i, (_, bound) in enumerate(CLIENT_BUCKETS):
            if duration_ns <= bound:
                h[i] += 1
        h[-2] += 1
        h[-1] += max(0, duration_ns)

    def record_db(self, operation: str, collection: str, duration_ns: int):
        """One completed data-kit operation, with declaration names, never SQL or parameters."""
        self.record_db_system("sqlite", operation, collection, duration_ns)

    def record_db_system(self, system: str, operation: str, collection: str, duration_ns: int):
        """One data operation on an engine (`sqlite` or `postgresql`; Platform 6.6, X-1407)."""
        with self.lock:
            self._observe(self.database, (system, operation, collection), duration_ns)

    def _address(self, host: str) -> str:
        """The `server_address` label: the first 64 hosts keep their own for the process's lifetime, then `other`."""
        if host not in self.server_addresses:
            if len(self.server_addresses) < 64:
                self.server_addresses.add(host)
            else:
                return "other"
        return host

    def record_client(self, method: str, host: str, status: str, duration_ns: int):
        """One completed client call. Keep the first 64 host values for the process's lifetime."""
        with self.lock:
            host = self._address(host)
            self._observe(self.client, (method_label(method), host, str(status)), duration_ns)

    def connection(self, host: str, event: str):
        """A client connection's change (X-1420): `opened` (a new one, carrying a request), `reused` (an idle one taken),
        `idled` (one given back), `closed` (one carrying a request) or `closed_idle` (an idle one)."""
        with self.lock:
            host = self._address(host)
            gauge = self.connections.setdefault(host, [0, 0])
            if event == "opened":
                self.opened[host] = self.opened.get(host, 0) + 1
            if event in ("opened", "reused"):
                gauge[0] += 1
            if event in ("idled", "closed"):
                gauge[0] = max(0, gauge[0] - 1)
            if event == "idled":
                gauge[1] += 1
            if event in ("reused", "closed_idle"):
                gauge[1] = max(0, gauge[1] - 1)

    def record_mail(self, host: str, outcome: str, duration_ns: int):
        """One message a mailer submitted or kept, by its server and its outcome. Keep the first 64 server values for the
        process's lifetime (X-1419)."""
        with self.lock:
            if host not in self.mail_servers:
                if len(self.mail_servers) < 64:
                    self.mail_servers.add(host)
                else:
                    host = "other"
            self._observe(self.mail, (host, outcome), duration_ns)

    def set_tracing(self, enabled: bool):
        with self.lock:
            self.tracing = enabled

    def spans_dropped(self, count: int = 1):
        with self.lock:
            self.dropped += max(0, count)

    def _jobs(self, out, family):
        """The four job families (X-1410), each job's series in name order."""
        jobs = self.jobs
        name, kind, help_ = JOBS[0]
        family(name, kind, help_)
        for n in sorted(jobs):
            for o in sorted(jobs[n]["runs"]):
                out.append(f"{name}{labels([('name', n), ('outcome', o)])} {jobs[n]['runs'][o]}")
        name, kind, help_ = JOBS[1]
        family(name, kind, help_)
        for n in sorted(jobs):
            h = jobs[n]["durations"]
            for i, (le, _) in enumerate(BUCKETS):
                out.append(f"{name}_bucket{labels([('name', n), ('le', le)])} {h[i]}")
            out.append(f"{name}_bucket{labels([('name', n), ('le', '+Inf')])} {h[-2]}")
            out.append(f"{name}_sum{labels([('name', n)])} {seconds(h[-1])}")
            out.append(f"{name}_count{labels([('name', n)])} {h[-2]}")
        for (name, kind, help_), key in ((JOBS[2], "waiting"), (JOBS[3], "running")):
            family(name, kind, help_)
            for n in sorted(jobs):
                out.append(f"{name}{labels([('name', n)])} {jobs[n][key]}")

    def exposition(self) -> str:
        with self.lock:
            out: List[str] = []

            def family(name, kind, help_):
                out.append(f"# HELP {name} {help_}")
                out.append(f"# TYPE {name} {kind}")

            name, kind, help_ = HTTP[0]
            family(name, kind, help_)
            for (m, r, s) in sorted(self.requests):
                out.append(f"{name}{labels([('method', m), ('route', r), ('status', s)])} {self.requests[(m, r, s)]}")
            name, kind, help_ = HTTP[1]
            family(name, kind, help_)
            for (m, r) in sorted(self.durations):
                h = self.durations[(m, r)]           # each bucket already counts every duration up to its bound
                for i, (le, _) in enumerate(BUCKETS):
                    out.append(f"{name}_bucket{labels([('method', m), ('route', r), ('le', le)])} {h[i]}")
                out.append(f"{name}_bucket{labels([('method', m), ('route', r), ('le', '+Inf')])} {h[-2]}")
                out.append(f"{name}_sum{labels([('method', m), ('route', r)])} {seconds(h[-1])}")
                out.append(f"{name}_count{labels([('method', m), ('route', r)])} {h[-2]}")
            name, kind, help_ = HTTP[2]
            family(name, kind, help_)
            for r in sorted(self.in_flight):
                out.append(f"{name}{labels([('route', r)])} {self.in_flight[r]}")
            name, kind, help_ = HTTP[3]
            family(name, kind, help_)
            for (r, c) in sorted(self.failures):
                out.append(f"{name}{labels([('route', r), ('code', c)])} {self.failures[(r, c)]}")
            if self.jobs is not None:
                self._jobs(out, family)
            for name in sorted(self.counters):
                names, series = self.counters[name]
                out.append(f"# HELP {name} Events recorded.")
                out.append(f"# TYPE {name} counter")
                for key in sorted(series):
                    out.append(f"{name}{labels(list(zip(names, key)))} {series[key]}")
            for (name, help_, names), series in zip(CLIENT_FAMILIES, (self.database, self.client)):
                if not series:
                    continue
                family(name, "histogram", help_)
                for key, h in sorted(series.items()):
                    pairs = list(zip(names, key))
                    for i, (le, _) in enumerate(CLIENT_BUCKETS):
                        out.append(f"{name}_bucket{labels(pairs + [('le', le)])} {h[i]}")
                    out.append(f"{name}_bucket{labels(pairs + [('le', '+Inf')])} {h[-2]}")
                    out.append(f"{name}_sum{labels(pairs)} {seconds(h[-1])}")
                    out.append(f"{name}_count{labels(pairs)} {h[-2]}")
            if self.connections:
                family(*CONNECTION_FAMILIES[0])
                for host in sorted(self.connections):
                    for state, n in zip(("active", "idle"), self.connections[host]):
                        out.append(f"{CONNECTION_FAMILIES[0][0]}{labels([('server_address', host), ('state', state)])} {n}")
            if self.opened:
                family(*CONNECTION_FAMILIES[1])
                for host in sorted(self.opened):
                    out.append(f"{CONNECTION_FAMILIES[1][0]}{labels([('server_address', host)])} {self.opened[host]}")
            if self.mail:
                name, help_, names = MAIL_FAMILY
                family(name, "histogram", help_)
                for key, h in sorted(self.mail.items()):
                    pairs = list(zip(names, key))
                    for i, (le, _) in enumerate(CLIENT_BUCKETS):
                        out.append(f"{name}_bucket{labels(pairs + [('le', le)])} {h[i]}")
                    out.append(f"{name}_bucket{labels(pairs + [('le', '+Inf')])} {h[-2]}")
                    out.append(f"{name}_sum{labels(pairs)} {seconds(h[-1])}")
                    out.append(f"{name}_count{labels(pairs)} {h[-2]}")
            if self.tracing:
                family("telemetry_spans_dropped_total", "counter", "Spans dropped before export.")
                out.append(f"telemetry_spans_dropped_total {self.dropped}")
            return "\n".join(out) + "\n"


def run(events: List[dict]) -> str:
    """The exposition after `events`, for the shared table: {"record": schema, "fields": [[name, text], ...]},
    {"start": route}, {"finish": {"method", "route", "status", "duration_ns", "failure"?}}, {"connection": {"host",
    "event"}} (`Registry.connection`), {"mail": {"host", "outcome", "duration_ns"}}; {"serving": {"ready",
    "started_ns"}} gives the exposition as the host serves it, its gauges at the end."""
    r = Registry()
    served = None
    for e in events:
        if "record" in e:
            r.count(e["record"], [tuple(f) for f in e["fields"]])
        elif "start" in e:
            r.request_started(e["start"])
        elif "db" in e:
            r.record_db(**e["db"])
        elif "client" in e:
            r.record_client(**e["client"])
        elif "connection" in e:
            r.connection(e["connection"]["host"], e["connection"]["event"])
        elif "mail" in e:
            r.record_mail(**e["mail"])
        elif "tracing" in e:
            r.set_tracing(e["tracing"])
        elif "dropped" in e:
            r.spans_dropped(e["dropped"])
        elif "jobs" in e:
            r.set_jobs(e["jobs"])
        elif "job" in e:
            j = e["job"]
            r.job_ended(j["name"], j["outcome"], j.get("duration_ns"))
        elif "job_gauges" in e:
            g = e["job_gauges"]
            r.job_gauges(g["name"], g["waiting"], g["running"])
        elif "serving" in e:
            served = e["serving"]
        else:
            f = e["finish"]
            r.request_finished(f["method"], f["route"], f["status"], f["duration_ns"], f.get("failure"))
    return r.exposition() + (gauges(served["ready"], served["started_ns"]) if served is not None else "")


REGISTRY = Registry()          # the process's registry
