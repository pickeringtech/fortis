"""The interpreter's HTTP host on Python's standard library (Platform 2.3; v0.3 R1, R3; X-886, X-899), the peer of
`fortis-runtime/src/server.rs`: it accepts connections, reads each request through the boundary
(`interpreter/boundary.py`), admits it through the lifecycle (`interpreter/lifecycle.py`), answers it through the
dispatcher with the program's values (`ProgramHost`), and stops gracefully.

- **Requests are tasks on host threads.** Each connection has a thread of its own and the lifecycle bounds how many
  requests are in flight (the pool's workers and its queue; past it a 503 problem, `http.overloaded`). The
  interpreter evaluates one request at a time, as its executor passes one baton between Python threads: a request
  waits for the evaluation lock, and its handler then runs to completion.
- **The boundary** (Platform 4.2; PLAT-08-04; X-945). Each request's head is judged by `boundary.read` under the
  boundary's limits and timeouts, as the Tokio host's gate judges it in front of hyper: a head it refuses (400, 408,
  411, 413, 414, 431) is answered with its problem and `Connection: close`, and the connection closes. The body must
  arrive within the body timeout (else a 408 problem `http.timeout`) and be UTF-8 (else a 400 problem
  `http.bad_body`, as one cut short is). A request is admitted when its head is accepted, and is in flight from
  then: a stop waits for it while its body is still arriving.
- **The request.** The request ID is the one it brings, when the dispatcher keeps it, or a fresh 128-bit one (X-887).
  Every request gets its access record, written before its answer, those the host answers itself included.
- **Stopping** (R3). SIGTERM or SIGINT (`serve`, on the main thread; on Windows also Ctrl-Break, X-1232), or a running
  server's `stop` (`start`): the lifecycle stops, so `/ready` answers 503; the listener closes, so intake stops; a
  request that arrives on an open connection gets a 503 problem, `http.stopping`. The requests in flight run to
  completion until the shutdown deadline; those still running then are reported once each, by request ID and route,
  and `serve` fails with `runtime.shutdown_deadline`, so the process exits 1."""
from __future__ import annotations

import contextlib
import http
import os
import secrets
import signal
import socket
import socketserver
import ssl
import threading
import time
from dataclasses import dataclass, replace
from typing import List, Optional, Tuple

from interpreter import boundary as b
from interpreter import dispatch as d
from interpreter import records
from interpreter import lifecycle as lc

TOO_LARGE = b.TOO_LARGE
FIRST_WRITE = 64 * 1024                # the part of a body that is sent with its head
BAD_BODY = b.BAD_BODY


@dataclass(frozen=True)
class Timeouts:
    """How long the host waits, in seconds (`boundary`'s module comment); a test may shorten them."""
    idle: float = b.IDLE_TIMEOUT_S
    head: float = b.HEAD_TIMEOUT_S
    body: float = b.BODY_TIMEOUT_S
    write: float = b.WRITE_TIMEOUT_S


class ProgramBackend:
    """A program's routes and values (`interpreter.http_host.ProgramHost`) as the server uses them."""

    def __init__(self, program_host):
        self.ph = program_host

    @property
    def routes(self):
        return self.ph.routes

    @property
    def metrics(self):
        return self.ph.it.metrics

    def set_phase(self, phase: str) -> None:
        self.ph.host.phase = phase

    def dispatch(self, method: str, target: str, body: str, headers, request_id: str) -> d.Response:
        return self.ph.dispatch(method, target, body, headers, None, request_id, getattr(_local, "arrived_ns", None), secure=getattr(_local, "secure", False), protocol=getattr(_local, "protocol", "1.1")).response

    def record(self, rec) -> None:
        self.ph.it.emit(rec)


def nodelay(sock: socket.socket) -> None:
    """An accepted connection sends each piece of an answer at once (TCP_NODELAY), as fortis-runtime's host does: no piece
    waits for the client's delayed acknowledgement (D-1856)."""
    try:
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    except OSError:
        pass


class _Connection(socketserver.BaseRequestHandler):
    def handle(self):
        self.server.fortis.connection(self.request)


# ---- one evaluation at a time (D-1126) ----------------------------------------------------------------------------
# The interpreter evaluates one thing at a time: a program and the handlers of every server it starts pass one baton.
# A handler takes it under its server's own lock (a server answers one request at a time, so a handler's request to
# its own server waits, and times out, as on the VM and natively). A program takes it when it starts its first server
# and gives it up only while it waits outside the interpreter: in a client's request, in `serve`, or while a server
# stops. A handler gives it up while its own client request waits, so another server's handler can answer it, but the
# program takes it back only once no handler is part-way through a request: a test whose request timed out goes on
# once the handler still running has finished, never beside it.
_BATON = threading.Lock()
_quiet = threading.Condition()                  # notified when a handler finishes its request
_begun = [0]                                    # handlers that have begun evaluating their request and not finished
_program = {"holds": False, "servers": 0}
_local = threading.local()


def _program_takes(block: bool = True) -> bool:
    """The program takes the baton once no handler is part-way through a request (with `block` false, only if it can
    at once). The program's thread waits as the executor's main task does, so a signal ends it meanwhile (D-2214)."""
    from interpreter.executor import SIGNAL_SLICE_S, main_acquire
    while True:
        if block:
            main_acquire(_BATON)
        elif not _BATON.acquire(blocking=False):
            return False
        with _quiet:
            if _begun[0] == 0:
                return True
        _BATON.release()
        if not block:
            return False
        with _quiet:
            while not _quiet.wait_for(lambda: _begun[0] == 0, timeout=SIGNAL_SLICE_S):
                pass


def hold_for_program() -> None:
    """The program starts a server: while one it started is alive, it holds the baton whenever it evaluates (a
    handler that starts a server already holds it)."""
    if getattr(_local, "serving", False):
        return
    _program["servers"] += 1
    if not _program["holds"]:
        _program_takes()
        _program["holds"] = True


def let_go_for_program() -> None:
    """A server the program started has stopped and its state is gone: with none left, the program no longer needs
    the baton."""
    if getattr(_local, "serving", False) or _program["servers"] == 0:
        return
    _program["servers"] -= 1
    if _program["servers"] == 0 and _program["holds"]:
        _program["holds"] = False
        _BATON.release()


def _give() -> str:
    """Give the baton up for a wait outside the interpreter: "serving" on a handler's thread, "program" for the
    program, "" when this thread holds none."""
    if getattr(_local, "serving", False):
        _BATON.release()
        return "serving"
    if _program["holds"]:
        _program["holds"] = False
        _BATON.release()
        return "program"
    return ""


def _take(who: str, block: bool = True) -> None:
    if who == "serving":
        _BATON.acquire()
    elif who == "program" and _program_takes(block):
        _program["holds"] = True


@contextlib.contextmanager
def outside():
    """A wait outside the interpreter (a client's request, `serve`): handlers may evaluate meanwhile, and this thread
    evaluates again only once the baton is free."""
    who = _give()
    try:
        yield
    finally:
        _take(who)


class _TCPServer(socketserver.ThreadingTCPServer):
    daemon_threads = True                  # a request still running at the deadline does not hold the process
    # SO_REUSEADDR on POSIX only, as Rust's std listener (fortis-runtime's) sets it: there it lets a restarted host
    # bind while its earlier connections wait in TIME_WAIT, and a port another socket listens on is still refused.
    # Windows' SO_REUSEADDR instead lets a second socket bind an address and port another socket is listening on, so
    # a port in use was not a startup failure there and `serve` went on serving beside its owner (D-2210).
    allow_reuse_address = os.name == "posix"
    # the listening socket's backlog: socketserver's default of 5 resets connections a burst opens at once, before the
    # host can admit them or answer the excess 503 (Platform 2.3; D-1059)
    request_queue_size = 1024

    def __init__(self, address, handler, max_connections: int = lc.MIN_CONNECTIONS):
        # an IPv6 listen address takes an IPv6 socket (X-950)
        if ":" in address[0]:
            self.address_family = socket.AF_INET6
        self.max_connections = max_connections
        self._open = 0                     # the connections open now, each on a thread of its own
        self._open_lock = threading.Lock()
        super().__init__(address, handler)

    def verify_request(self, request, client_address):
        """At most `max_connections` open at once (X-961, D-1163): one more is closed as soon as it is accepted,
        unanswered and unrecorded, before a thread is started for it, as fortis-runtime's host drops it."""
        with self._open_lock:
            if self._open >= self.max_connections:
                return False
            self._open += 1
            return True

    def process_request_thread(self, request, client_address):
        try:
            super().process_request_thread(request, client_address)
        finally:
            with self._open_lock:
                self._open -= 1

    def finish_request(self, request, client_address):
        """On the connection's own thread: with HTTPS (X-942), the TLS handshake first, within the time a request's
        head has; a client that does not complete it is dropped, and no request of its is answered or recorded (as
        fortis-runtime's host). The boundary then reads the secured socket as it reads a plain one (X-945)."""
        nodelay(request)
        tls = self.fortis.tls
        if tls is None:
            return super().finish_request(request, client_address)
        try:
            request.settimeout(self.fortis.timeouts.head)
            secured = tls.wrap_socket(request, server_side=True)
        except (ssl.SSLError, OSError):
            return
        try:
            super().finish_request(secured, client_address)
        finally:
            try:
                secured.close()
            except OSError:
                pass


def _phrase(status: int) -> str:
    try:
        return http.HTTPStatus(status).phrase
    except ValueError:
        return ""


class Server:
    def __init__(self, backend, address: str = "127.0.0.1", port: int = 0, deadline_s: float = 30.0,
                 workers: Optional[int] = None, capacity: Optional[int] = None,
                 limits: b.Limits = b.Limits(), timeouts: Timeouts = Timeouts(), tls: Optional[ssl.SSLContext] = None,
                 max_connections: Optional[int] = None, trusted_proxies=()):
        self.backend = backend
        self.trusted_proxies = trusted_proxies
        self.address, self.port, self.deadline_s = address, port, deadline_s
        self.limits, self.timeouts = limits, timeouts
        self.tls = tls                              # HTTPS (X-942)
        n = workers if workers is not None else lc.workers(os.cpu_count() or 1)
        self.lifecycle = lc.Lifecycle(capacity if capacity is not None else lc.capacity(n))
        # connections open at once (X-961): twice the capacity, never fewer than 256, unless a test names a cap
        self.max_connections = max_connections if max_connections is not None else lc.max_connections(self.lifecycle.capacity)
        self.lock = threading.Condition()           # the lifecycle's lock; notified when a request finishes
        self.evaluate = threading.Lock()            # one evaluation at a time (the interpreter's baton)
        self.httpd: Optional[_TCPServer] = None
        self.loop: Optional[threading.Thread] = None
        self.stopping = threading.Event()
        # the files of the head's `files:` (Platform 4.2; X-1366), and their one bucket: they are one route to `limits:`
        self.files = getattr(backend.ph, "files", None) if isinstance(backend, ProgramBackend) else None
        from interpreter import request_limits
        self.file_bucket = request_limits.Buckets()
        # upload routes (Platform 4.2, Uploads; X-1408): the head's body bound is the largest of their limits, the
        # route's own is checked once the route is known, and their bodies in memory at once are bounded
        uploads = [self.upload_limit(r) for r in backend.routes if getattr(r, "upload", False)] if isinstance(backend, ProgramBackend) else []
        self.head_limits = replace(limits, body=max([limits.body] + uploads))
        self.upload_memory = max([b.UPLOAD_MEMORY] + [2 * n for n in uploads])
        self.upload_held = 0

    def upload_limit(self, route) -> int:
        """An upload route's body limit: its `bodyBytes` and the server's, the smaller winning, 8 MiB by default."""
        from interpreter import request_limits as rl
        limit = rl.effective(route.limits, self.backend.ph.host.limits)[0].body_bytes
        return b.UPLOAD_BODY if limit is None else limit

    def file_reply(self, head, rid: str):
        found = self.files.find(self.backend.routes, head.method, head.target) if self.files is not None else None
        return self.files.reply(found, head.headers, rid) if found is not None else None

    # ---- the lifecycle ------------------------------------------------------------------------------------------
    def bind(self) -> int:
        self.httpd = _TCPServer((self.address, self.port), _Connection, self.max_connections)
        self.httpd.fortis = self
        self.port = self.httpd.server_address[1]
        with self.lock:
            self.lifecycle.begin()
            self.backend.set_phase(self.lifecycle.phase)
        self.loop = threading.Thread(target=self.httpd.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True,
                                     name="fortis-host")
        self.loop.start()
        return self.port

    def stop(self) -> List[Tuple[str, str]]:
        """Stop and wait for the requests and the runs of jobs in flight until the deadline: those still running, each
        reported (a run by its job and run ID; Platform 5.5)."""
        stopped_at = time.monotonic()
        with self.lock:
            self.lifecycle.stop()
            self.backend.set_phase("stopping")
        # the scheduler stops with intake, and the runs still waiting are dropped, each job's counted (X-1410)
        ph = self.backend.ph if isinstance(self.backend, ProgramBackend) and hasattr(self.backend.ph, "stop_jobs") else None
        if ph is not None:
            ph.stop_jobs()
        self.stopping.set()
        who = _give()                           # the requests in flight finish meanwhile (D-1126)
        if self.httpd is not None:
            self.httpd.shutdown()               # the accept loop ends
            self.httpd.server_close()           # and the listening socket closes: intake stops
        with self.lock:
            self.lock.wait_for(lambda: self.lifecycle.in_flight() == 0, timeout=self.deadline_s)
            unfinished = self.lifecycle.unfinished()
        runs = ph.jobs_still_running(max(0.0, self.deadline_s - (time.monotonic() - stopped_at))) if ph is not None else []
        # a request or a run still running at the deadline keeps the baton: the program goes on to report and exit
        # beside it
        _take(who, block=not unfinished and not runs)
        for rid, route in unfinished:
            self.backend.record(lc.still_running(rid, route))
        from interpreter import tracing
        tracing.flush(max(0, self.deadline_s - (time.monotonic() - stopped_at)))
        return unfinished + [(r.id, ph.job_ends[r.job].spec.name) for r in runs]

    # ---- one connection -----------------------------------------------------------------------------------------
    def connection(self, sock: socket.socket) -> None:
        try:
            self.serve_connection(sock)
        except OSError:
            pass                                # the client went away, or a write made no progress in time
        finally:
            try:
                sock.close()
            except OSError:
                pass

    def serve_connection(self, sock: socket.socket) -> None:
        if isinstance(self.backend, ProgramBackend):
            return self.serve_program_connection(sock)
        buf = bytearray()
        while True:
            got = self.read_head(sock, buf)
            if got is None:                     # idle past the timeout, or closed before a request began
                self.close(sock)
                return
            if got[0] == "refused":
                return self.refused(sock, got[1])
            _, head, taken = got
            del buf[:taken]
            rid = d.request_id(head.headers, secrets.token_hex(16))
            route = d.label(self.backend.routes, head.method, head.target)
            # admitted when its head is accepted: from then the request is in flight, so a stop waits for it while
            # its body is still arriving (R3), and the body has the body timeout to arrive
            try:
                with self.lock:
                    ticket = self.lifecycle.admit(rid, route)
            except lc.Refused as r:
                return self.refuse(sock, lc.unavailable(r.code, rid), head.method, route, rid, r.code, head.http10, head.headers)
            try:
                if head.expect_continue and head.length > 0:
                    self.send(sock, b"HTTP/1.1 100 Continue\r\n\r\n")
                body, code = self.read_body(sock, buf, head.length)
            except BaseException:
                self.finish(ticket)
                raise
            if code is not None:
                self.finish(ticket)
                status = {b.TOO_LARGE: 413, b.TIMEOUT: 408}.get(code, 400)
                return self.refuse(sock, b.answer(b.Refusal(status, code), rid), head.method, route, rid, code, head.http10, head.headers)
            try:
                # a request's duration runs from here, as fortis-runtime's dispatcher starts it, and includes any wait
                # for the baton: the access record and `/metrics` agree on every backend
                _local.arrived_ns = time.monotonic_ns()
                with self.evaluate, _BATON:         # this server's one request at a time, then the interpreter's baton
                    _local.serving = True
                    _local.secure = self.tls is not None
                    _local.protocol = "1.0" if head.http10 else "1.1"
                    with _quiet:
                        _begun[0] += 1
                    try:
                        resp = self.backend.dispatch(head.method, head.target, body, head.headers, rid)
                    finally:
                        _local.serving = False
                        with _quiet:
                            _begun[0] -= 1
                            _quiet.notify_all()
                self.write(sock, resp, head.method, head.close, head.http10)
            finally:
                self.finish(ticket)
            if head.close:
                self.close(sock)
                return

    @contextlib.contextmanager
    def evaluation_slot(self):
        """Hold the evaluator only while executing program work, never while a body arrives."""
        with self.evaluate, _BATON:
            _local.serving = True
            with _quiet: _begun[0] += 1
            try: yield
            finally:
                _local.serving = False
                with _quiet:
                    _begun[0] -= 1
                    _quiet.notify_all()

    def serve_program_connection(self, sock):
        """The socket thread owns the response deadline; the evaluator may finish later."""
        from interpreter import files as fs, request_limits as rl, tracing
        buf = bytearray()
        ph = self.backend.ph
        while True:
            got = self.read_head(sock, buf)
            if got is None: return
            if got[0] == "refused": return self.refused(sock, got[1])
            _, head, taken = got
            del buf[:taken]
            if head.length > self.limits.body and not self.upload_route(head):
                # past the host's 1 MiB, only an upload route's body is read (X-1408): any other is refused as the head was
                return self.refused(sock, b.Refusal(413, b.TOO_LARGE, head.method, head.target, head.headers))
            started = time.monotonic_ns()
            rid = d.request_id(head.headers, secrets.token_hex(16))
            segs = d.normalise(head.target.split('#',1)[0].partition('?')[0] or '/')
            found, _ = d.route_for(ph.routes, d.request_method(ph.routes,head.method,head.target,ph), segs, rid) if segs is not None else (None,None)
            route = found[1] if found else None
            # a path no route matches may be a file's (Platform 4.2; X-1366): the table answers it here, without the program
            file = self.file_reply(head,rid) if found is None else None
            label = route.template if route else file.route if file else d.UNMATCHED
            if label == fs.LABEL: limits, rates = rl.effective(rl.Limits(),ph.host.limits)
            else: limits, rates = (rl.effective(route.limits,ph.host.limits)[0] if route and route.kind == 'handler' else rl.Limits()), []
            deadline = started + limits.timeout_ns if limits.timeout_ns is not None else None
            client, secure, malformed = rl.forwarded(sock.getpeername()[0], self.tls is not None, head.headers, self.trusted_proxies)
            req = d.Request(head.method,head.target,list(head.headers),"",started,secure,client,False,True)
            try:
                with self.lock: ticket = self.lifecycle.admit(rid,label)
            except lc.Refused as refused:
                return self.refuse(sock,lc.unavailable(refused.code,rid),head.method,label,rid,refused.code,head.http10,head.headers,secure)
            with tracing.activate(None):
                span = tracing.server_span(head.method, label, secure, head.headers)
                if span is not None: span.attrs['network.protocol.version'] = '1.0' if head.http10 else '1.1'
                trace = tracing.capture()
                if malformed:
                    self.backend.record(records.request_log('warn', 'invalid forwarded hop; using peer address', 'http', {}, rid, label))
            ph.it.metrics.request_started(label)
            done = threading.Event()
            result = []
            close_early = threading.Event()
            pending = [2]             # the handler and the socket response each own part of the in-flight slot
            def complete(pending=pending, ticket=ticket):
                with self.lock:
                    pending[0] -= 1
                    if pending[0] == 0:
                        self.lifecycle.finish(ticket)
                        self.lock.notify_all()
            def evaluate_request(req=req, route=route, found=found, deadline=deadline, rid=rid, label=label, head=head,
                                 done=done, result=result, close_early=close_early, complete=complete, trace=trace, held=[]):
                try:
                    with rl.activate(deadline), tracing.activate(trace):
                        with self.evaluation_slot():
                            if rl.remaining_ns() == 0: return
                            identity = ph.prepare(req,rid)
                            answer = d.preflight(ph.host,found[0],route,req,identity,rid,ph) if found else None
                            if answer is not None:
                                if head.length > 0: close_early.set()
                                if answer.log is not None: self.backend.record(answer.log)    # a scope refusal's record (X-1417)
                                from interpreter import sessions
                                sessions.finish(answer)
                                headers = ([] if answer.content is None else [('Content-Type',answer.content)]) + answer.extra + [('X-Request-Id',rid)]
                                result.append((d.Response(answer.status,headers,answer.body),answer.failure))
                                return
                        upload = route is not None and route.upload
                        code = None
                        if upload:
                            # an upload route's own limit, then the host's memory, before any of the body is read (X-1408)
                            if head.length > self.upload_limit(route): code = b.TOO_LARGE
                            else:
                                with self.lock:
                                    if self.upload_held + head.length > self.upload_memory: code = lc.OVERLOADED
                                    else: self.upload_held += head.length; held.append(head.length)
                            if code == lc.OVERLOADED:
                                result.append((lc.unavailable(code,rid),code))
                                if head.length > 0: close_early.set()
                                return
                        if code is None:
                            if head.expect_continue and head.length > 0: self.send(sock,b'HTTP/1.1 100 Continue\r\n\r\n')
                            body,code = self.read_body(sock,buf,head.length,upload)
                        if code is not None:
                            status = {b.TOO_LARGE:413,b.TIMEOUT:408}.get(code,400)
                            result.append((b.answer(b.Refusal(status,code),rid),code))
                        else:
                            with self.evaluation_slot():
                                if rl.remaining_ns() == 0: return
                                req.body, req.prechecked = body, True
                                out = d.dispatch(ph.host,req,identity,rid,ph)
                                result.append((out.response,out.failure))
                finally:
                    if held:
                        with self.lock: self.upload_held -= held.pop()
                    try:
                        if req.handler_started and deadline is not None and time.monotonic_ns() >= deadline:
                            with tracing.activate(trace):
                                self.backend.record(records.request_log('warn','handler finished after request deadline','http',{'lateness_ns':str(time.monotonic_ns()-deadline)},rid,label))
                    finally:
                        done.set()
                        complete()
            def answer_file(req=req, rid=rid, head=head, done=done, result=result, close_early=close_early, complete=complete,
                            trace=trace, file=file, limits=limits, rates=rates):
                try:
                    with tracing.activate(trace):
                        with self.lock: retry = self.file_bucket.take('address:' + rl.address_key(req.client),rates,time.monotonic_ns()) if rates else 0
                        if retry:
                            if head.length > 0: close_early.set()
                            a = d.problem(429,'http.rate_limited',rid)
                            result.append((d.Response(a.status,[('Content-Type',a.content),('Retry-After',str(retry)),('X-Request-Id',rid)],a.body),a.failure))
                            return
                        if limits.body_bytes is not None and head.length > limits.body_bytes: code = b.TOO_LARGE
                        else:
                            if head.expect_continue and head.length > 0: self.send(sock,b'HTTP/1.1 100 Continue\r\n\r\n')
                            _,code = self.read_body(sock,buf,head.length)
                        if code is not None: result.append((b.answer(b.Refusal({b.TOO_LARGE:413,b.TIMEOUT:408}.get(code,400),code),rid),code))
                        else: result.append((file.response,file.failure))
                finally:
                    done.set()
                    complete()
            if file is not None and head.length == 0: answer_file()     # nothing to wait for: the connection's own thread
            else: threading.Thread(target=evaluate_request if file is None else answer_file,daemon=True,name='fortis-request').start()
            try:
                wait = None if deadline is None else max(0,(deadline-time.monotonic_ns())/1e9)
                done.wait(wait)
                timed_out = deadline is not None and time.monotonic_ns() >= deadline
                if timed_out:
                    a = d.limit_answer(route,503,'http.timeout',rid) if route else d.problem(503,'http.timeout',rid)
                    response = d.Response(a.status,[('Content-Type',a.content)]+a.extra+[('X-Request-Id',rid)],a.body)
                    failure = 'http.timeout'
                elif result:
                    response,failure = result[0]
                else:
                    response,failure = lc.unavailable('runtime.defect',rid),'runtime.defect'
                if span is not None:
                    span.attrs['http.response.status_code'] = response.status
                    if response.status >= 500: span.error(failure or 'http.internal_error')
                with tracing.activate(trace):
                    duration = time.monotonic_ns()-started
                    ph.it.metrics.request_finished(head.method,label,response.status,duration,failure)
                    record = records.access(rid,head.method,label,response.status,duration,failure)
                    record.update(client=client,scheme='https' if secure else 'http')
                    if timed_out: record['timeout'] = True
                    self.backend.record(record)
                    tracing.finish(span)
                    close = head.close or timed_out or close_early.is_set() or failure in (b.TOO_LARGE,b.TIMEOUT,b.BAD_BODY)
                    self.write(sock,response,head.method,close,head.http10)
                    if close:
                        self.close(sock)
                        return
            finally:
                with tracing.activate(None): tracing.finish(span)
                complete()

    def finish(self, ticket: int) -> None:
        """An admitted request has been answered: a stop waiting for the requests in flight is told."""
        with self.lock:
            self.lifecycle.finish(ticket)
            self.lock.notify_all()

    def read_head(self, sock: socket.socket, buf: bytearray):
        """The next request's head, by `boundary.read`: ("head", Head, bytes taken), ("refused", Refusal), or None
        when the connection idles past the timeout or closes before a request begins. Empty lines before a request
        are discarded as they come; the head timeout runs from its first byte."""
        idle_until = time.monotonic() + self.timeouts.idle
        until = None                            # the head's deadline, once its first byte has come
        unjudged, fresh = len(buf), False
        while True:
            if until is None:
                del buf[:b.empty_lines(bytes(buf))]
                if buf and buf != b"\r":
                    until, fresh = time.monotonic() + self.timeouts.head, True
            if until is not None and (fresh or b.worth_reading(bytes(buf), unjudged, self.head_limits)):
                fresh, unjudged = False, 0
                got = b.read(bytes(buf), self.head_limits)
                if got[0] != "more":
                    return got
            left = (until if until is not None else idle_until) - time.monotonic()
            if left <= 0:
                return None if until is None else ("refused", b.Refusal(408, b.TIMEOUT))
            sock.settimeout(left)
            try:
                data = sock.recv(65536)
            except socket.timeout:
                continue
            if not data:
                return None if until is None else ("refused", b.Refusal(400, b.BAD_REQUEST))
            buf += data
            unjudged += len(data)

    def upload_route(self, head) -> bool:
        """Whether the request's route binds an upload form."""
        if not isinstance(self.backend, ProgramBackend): return False
        ph = self.backend.ph
        segs = d.normalise(head.target.split('#',1)[0].partition('?')[0] or '/')
        found, _ = d.route_for(ph.routes, d.request_method(ph.routes,head.method,head.target,ph), segs, '') if segs is not None else (None,None)
        return found is not None and found[1].upload

    def read_body(self, sock: socket.socket, buf: bytearray, length: int, upload: bool = False) -> Tuple[Optional[str], Optional[str]]:
        """The body the head frames, within the body timeout: (text, None), or (None, the failure's code). An upload
        route's body is bytes, and has a second more for every 64 KiB it declares (Platform 4.2, Uploads; X-1408)."""
        until = time.monotonic() + self.timeouts.body + (length // b.UPLOAD_PACE if upload else 0)
        while len(buf) < length:
            left = until - time.monotonic()
            if left <= 0:
                return None, b.TIMEOUT
            try:
                sock.settimeout(left)
                data = sock.recv(65536)
            except socket.timeout:
                continue
            except OSError:                              # a deadline's 503 closed the connection while we read (D-1312)
                return None, b.BAD_BODY
            if not data:
                return None, b.BAD_BODY
            buf += data
        raw = bytes(buf[:length])
        del buf[:length]
        if upload:
            return raw, None
        try:
            return raw.decode("utf-8"), None
        except UnicodeDecodeError:
            return None, b.BAD_BODY

    def refused(self, sock: socket.socket, r: b.Refusal) -> None:
        """A head the boundary refused: its problem, recorded, then the connection closes."""
        rid = d.request_id(r.headers, secrets.token_hex(16)) if r.headers is not None else secrets.token_hex(16)
        route = d.label(self.backend.routes, r.method, r.target) if r.target is not None else d.UNMATCHED
        if route == d.UNMATCHED and r.target is not None and self.files is not None:
            found = self.files.find(self.backend.routes, r.method, r.target)
            route = "files" if found is not None and found.kind in ("file", "redirect") else route
        self.refuse(sock, b.answer(r, rid), r.method, route, rid, r.code, headers=r.headers or [])

    def refuse(self, sock, resp: d.Response, method: str, route: str, rid: str, code: str, http10: bool = False, headers=(), secure: Optional[bool] = None) -> None:
        """A request the host answers itself (503, 408, 400, and the boundary's refusals): counted and recorded as
        the dispatcher records its own, then answered with `Connection: close`, and the connection closes."""
        from interpreter import tracing
        with tracing.activate(None):
            span = tracing.server_span(method, route, self.tls is not None if secure is None else secure, headers)
            if span is not None:
                span.attrs['network.protocol.version'] = '1.0' if http10 else '1.1'
                span.attrs['http.response.status_code'] = resp.status
                if resp.status >= 500: span.error(code)
            try:
                self.backend.record(records.access(rid, method, route, resp.status, 0, code))
            finally:
                tracing.finish(span)
        self.backend.metrics.request_started(route)
        self.backend.metrics.request_finished(method, route, resp.status, 0, code)
        if not any(k.lower() == "connection" for k, _ in resp.headers):
            resp = d.Response(resp.status, resp.headers + [("Connection", "close")], resp.body)
        self.send(sock, b.wire(resp, http10))
        self.linger(sock)

    def close(self, sock: socket.socket) -> None:
        try:
            sock.shutdown(socket.SHUT_WR)
        except OSError:
            pass

    def linger(self, sock: socket.socket) -> None:
        """End the connection after a refusal, reading and discarding for a moment what the client still sends, so
        that it reads the answer rather than a reset."""
        try:
            sock.shutdown(socket.SHUT_WR)
        except OSError:
            return
        until = time.monotonic() + b.LINGER_S
        while True:
            left = until - time.monotonic()
            if left <= 0:
                return
            sock.settimeout(left)
            try:
                if not sock.recv(65536):
                    return
            except OSError:
                return

    def send(self, sock: socket.socket, data: bytes) -> None:
        """Write all of `data`; a write that makes no progress for the write timeout fails."""
        view = memoryview(data)
        while view:
            sock.settimeout(self.timeouts.write)
            view = view[sock.send(view):]

    def write(self, sock: socket.socket, resp: d.Response, method: str, close: bool, http10: bool = False) -> None:
        """The response in the request's own version, `HTTP/1.0` to an HTTP/1.0 client, as hyper answers for
        fortis-runtime's host (D-1164)."""
        suppressed = b.bodyless(resp.status)
        data = b'' if suppressed else resp.body if isinstance(resp.body, bytes) else resp.body.encode("utf-8")
        lines = [f"{'HTTP/1.0' if http10 else 'HTTP/1.1'} {resp.status} {_phrase(resp.status)}"] + [f"{k}: {v}" for k, v in resp.headers if not suppressed or k.lower() != 'content-length']
        if not suppressed:
            lines.append(f"Content-Length: {len(data)}")
        if close:
            lines.append("Connection: close")
        head = "\r\n".join(lines) + "\r\n\r\n"
        assert head.isascii(), "response header is not ASCII"
        head = head.encode("ascii")
        if method == "HEAD":
            return self.send(sock, head)
        # the head goes with the body's first part, in one write; the rest is sent from the body itself, so a slow client
        # holds no copy of a file that every request shares (X-1366)
        self.send(sock, head + data[:FIRST_WRITE])
        if len(data) > FIRST_WRITE:
            self.send(sock, memoryview(data)[FIRST_WRITE:])


class Running:
    """A server `start` started (R13): it serves on its own threads until `stop`."""

    def __init__(self, server: Server):
        self.server = server
        self.stopped: Optional[List[Tuple[str, str]]] = None

    def port(self) -> int:
        return self.server.port

    def stop(self) -> List[Tuple[str, str]]:
        if self.stopped is None:
            self.stopped = self.server.stop()
        return self.stopped


def start(backend, port: int, deadline_s: float, address: str = "127.0.0.1", **kw) -> Running:
    s = Server(backend, address, port, deadline_s, **kw)
    s.bind()
    # a started server runs no job by itself: its test runs them (`runJobs()`, `advance(by:)`; X-1410)
    if isinstance(backend, ProgramBackend) and hasattr(backend.ph, "begin_jobs"):
        backend.ph.begin_jobs(manual=True)
    return Running(s)


def shutdown_signals() -> tuple:
    """The signals `serve` takes as a shutdown request (Platform 2.3): SIGTERM and SIGINT, and on Windows, where
    SIGTERM from another process is a hard kill, SIGBREAK too, the console Ctrl-Break a harness or service manager
    sends to the program's own process group (X-1232), as fortis-runtime's host takes it."""
    return (signal.SIGTERM, signal.SIGINT) + ((signal.SIGBREAK,) if hasattr(signal, "SIGBREAK") else ())


def serve(backend, port: int, deadline_s: float, address: str = "127.0.0.1", **kw) -> List[Tuple[str, str]]:
    """Serve until a shutdown request (`shutdown_signals`, when called on the main thread) and the shutdown that
    follows: the requests still running at the deadline, each by request ID and route (empty when every request was
    answered)."""
    s = Server(backend, address, port, deadline_s, **kw)
    previous = {}
    try:
        # the signals are taken before the port is bound, as fortis-runtime's host takes them: once it accepts
        # connections, a shutdown request is graceful (D-2276)
        if threading.current_thread() is threading.main_thread():
            for sig in shutdown_signals():
                previous[sig] = signal.signal(sig, lambda *_: s.stopping.set())
        s.bind()
        # the jobs run on workers of their own, as many as the request pool's, each run under the baton (X-1410)
        if isinstance(backend, ProgramBackend) and hasattr(backend.ph, "begin_jobs"):
            backend.ph.begin_jobs(manual=False, evaluate=s.evaluation_slot, workers=lc.workers(os.cpu_count() or 1))
        with outside():                         # the handlers evaluate while the program waits here (D-1126)
            while not s.stopping.wait(0.1):
                pass
    finally:
        for sig, h in previous.items():
            signal.signal(sig, h)
    return s.stop()
