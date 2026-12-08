"""The host's lifecycle (Platform 2.3; v0.3 R1, R3; X-886, X-899), the peer of `fortis-runtime/src/lifecycle.rs`:
which requests the bounded pool of request tasks admits, the phase `/ready` reads, and what the shutdown deadline
reports. Both languages run the case table `tests/cases/http/lifecycle.json`; the interpreter's server
(`interpreter/server.py`) drives this one.

A request is admitted only while serving, and only while fewer than `capacity` are in flight (the pool's workers and
its bounded queue); past it, a 503 problem `http.overloaded`, and while stopping `http.stopping`. A stop ends intake
once and `/ready` answers 503 from then on. The requests still in flight at the shutdown deadline are reported once
each, by request ID and route, and the host exits 1; with none, it exits 0."""
from __future__ import annotations

from typing import List, Tuple

from interpreter import dispatch as d
from interpreter import jsonwire, records

MIN_WORKERS = 4
QUEUE_PER_WORKER = 16
OVERLOADED = "http.overloaded"
STOPPING = "http.stopping"
DEADLINE = "runtime.shutdown_deadline"
PORT_UNAVAILABLE = "runtime.port_unavailable"
STILL_RUNNING = "request still running at the shutdown deadline"


def workers(available: int) -> int:
    return max(available, MIN_WORKERS)


def capacity(n_workers: int) -> int:
    return n_workers + n_workers * QUEUE_PER_WORKER


MIN_CONNECTIONS = 256                                       # the fewest connections a host holds open (X-961)


def max_connections(cap: int) -> int:
    """How many connections a host holds open at once (X-961, D-1163): twice the requests it may have in flight, and
    never fewer than MIN_CONNECTIONS. One more is closed as soon as it is accepted, unanswered and unrecorded, before
    a thread is started for it; fortis-runtime's `lifecycle::max_connections` is the same rule."""
    return max(cap * 2, MIN_CONNECTIONS)


class Refused(Exception):
    """A request the host does not admit; `code` is the 503 problem's failure code."""

    def __init__(self, code: str):
        super().__init__(code)
        self.code = code


class Lifecycle:
    def __init__(self, cap: int):
        self.phase = "starting"
        self.capacity = cap
        self.next = 0
        self.flight: List[Tuple[int, str, str]] = []     # (ticket, request ID, route), in arrival order

    def begin(self) -> None:
        if self.phase == "starting":
            self.phase = "serving"

    def admit(self, request_id: str, route: str) -> int:
        if self.phase == "serving" and len(self.flight) < self.capacity:
            self.next += 1
            self.flight.append((self.next, request_id, route))
            return self.next
        raise Refused(OVERLOADED if self.phase == "serving" else STOPPING)

    def finish(self, ticket: int) -> None:
        self.flight = [f for f in self.flight if f[0] != ticket]

    def stop(self) -> bool:
        first = self.phase != "stopping"
        self.phase = "stopping"
        return first

    def in_flight(self) -> int:
        return len(self.flight)

    def unfinished(self) -> List[Tuple[str, str]]:
        return [(rid, route) for _, rid, route in self.flight]

    def exit_code(self) -> int:
        return 1 if self.flight else 0


def unavailable(code: str, request_id: str) -> d.Response:
    return d.Response(503, [("Content-Type", d.PROBLEM), ("X-Request-Id", request_id)], jsonwire.problem(503, code, request_id))


def stop_deadline_line(requests: int) -> str:
    """The failure a stop that reached its deadline ends the process with (X-960): a destroyed server has no outcome to
    fail with, so the report is this one line and the process exits 1. fortis-runtime's `stop_deadline_line` is the
    same line."""
    return ('{"code": "%s", "kind": "runtime-failure", "payload": {"requests": %d}, "reported_by": "host", "rule": "LANG-12-04"}'
            % (DEADLINE, requests))


def still_running(request_id: str, route: str) -> dict:
    """The record that names a request still running at the shutdown deadline."""
    return records.request_log("error", STILL_RUNNING, "host", {}, request_id, route)
