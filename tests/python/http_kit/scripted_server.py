"""The scripted server the HTTP client's tests talk to (Platform 4.6, 8.3; v0.3 R6; X-940).

It answers by the request's path, with fixed behaviour, on four loopback listeners: `http` (plain), `https` (the
test authority's certificate for 127.0.0.1 and localhost), `wrongName` (a certificate the authority signed for
other.test only) and `untrusted` (a self-signed certificate). A fifth, `other`, is a second plain server that counts
the connections made to it (X-1359). Two more, `keep` (plain) and `keepTls` (the `https` certificate), serve many
requests on one connection and count the connections they accept, for the client's pool (Platform 4.6.1, X-1420;
their paths are listed below the others). The material is tests/fixtures/tls/material.json. It
writes its answers byte by byte, so it can send what no well-behaved server would.

    /echo                       200: the request as received, its port written `PORT`, as JSON {"raw": ...}
    /status/<code>              <code> with the body `status <code>`
    /redirect/<code>/<n>        <code> to /redirect/<code>/<n-1>; at 0 the echo
    /redirect-absolute          302 to the absolute URL of /echo on the same listener
    /redirect-other-origin      302 to /echo on `localhost` rather than 127.0.0.1 (another origin, same server)
    /redirect-insecure          302 to http://127.0.0.1:<http>/echo (from https, a downgrade)
    /redirect-external          302 to http://example.invalid/
    /redirect-to-other          307 to /echo on `localhost` at the `other` listener: another server, by another host
    /seen-by-other              200 with how many connections the `other` listener has taken, this question's own aside
    /sni                        200 with the server name the client's TLS handshake sent, or `-` without one
    /redirect-loop              302 to itself
    /redirect-bad               302 to a Location that is not a URL reference
    /no-location                302 without a Location: the response itself
    /big/<n>                    200 with <n> bytes of `x`, by Content-Length
    /chunked                    200, chunked: `hello, ` then `world`
    /chunked-big/<n>            200, chunked: <n> bytes of `x` in chunks of 1000
    /chunked-wrap               200, chunked: one byte, then a chunk of size 2^64 - 1 and 4 MiB of `B`, then closes
    /eof                        200 without a length: `to the end`, then the connection closes (over TLS after the
                                server's `close_notify`)
    /eof-unnotified             as /eof, but over TLS the connection closes without `close_notify` (a truncation)
    /eof-reset                  200 without a length: `to the`, then the connection is reset
    /eof-bad-record             200 without a length: `to the`, then over TLS a record that fails its authentication,
                                then the connection closes
    /slow                       200 after two seconds
    /slow-body                  200 with a Content-Length of 10, one byte every 0.4 seconds
    /bad-status                 a status line that is not HTTP's
    /bad-header                 a header line without a colon
    /many-headers               101 header lines
    /latin1                     200 with a body that is not UTF-8
    /continue                   100 Continue, then 200 `after continue`
    /headers                    200 with two `Set-Cookie` headers and an empty body
    /no-content                 204
    /conflicting-length         two different Content-Length values
    /close                      the connection closed without an answer
Anything else is 404 `not found`.

On `keep` and `keepTls`, a connection serves request after request until the client closes it, ten seconds pass
without one, or an answer below closes it; every answer has a `Content-Length` unless it says otherwise:

    /keep                       200 `kept`
    /keep-echo                  200: the request as received, as /echo, its port written `PORT`
    /keep-slow                  200 `kept` after 0.3 seconds
    /keep-chunked               200, chunked: `kept`
    /keep-close                 200 `kept` with `Connection: close`, then the connection closes
    /keep-eof                   200 `kept` without a length, then the connection closes (over TLS after `close_notify`)
    /keep-http10                `HTTP/1.0 200` `kept` (the connection stays open, but an HTTP/1.0 answer is no promise)
    /keep-alive-1               200 `kept` with `Keep-Alive: timeout=1`
    /keep-then-close            200 `kept`, then the connection closes without saying so
    /keep-drop-next             200 `kept`; the next request on the connection is read, and the connection closed
                                without an answer
    /keep-count                 (on `http`) how many connections `keep` and `keepTls` took, this question's own aside

Run as a script, it prints one JSON line, `{"http": port, "https": port, "wrongName": port, "untrusted": port, "other": port,
"keep": port, "keepTls": port}`,
then serves until its standard input closes, or for ten minutes at most."""
from __future__ import annotations

import json
import os
import socket
import ssl
import struct
import sys
import threading
import time
from typing import Dict, Optional

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
MATERIAL = os.path.join(ROOT, "tests", "fixtures", "tls", "material.json")
LISTENERS = ("http", "https", "wrongName", "untrusted")
KEEPING = ("keep", "keepTls")


def material_path(name: str) -> str:
    return os.path.join(os.path.dirname(MATERIAL), name)


def material() -> dict:
    """The material's texts: `authority`, and each listener's `certificate` and `key`."""
    with open(MATERIAL, encoding="utf-8") as f:
        index = json.load(f)

    def text(name):
        with open(material_path(name), encoding="utf-8") as f:
            return f.read()
    out = {"authority": text(index["authority"])}
    for k in ("server", "wrongName", "untrusted"):
        out[k] = {"certificate": text(index[k]["certificate"]), "key": text(index[k]["key"]),
                  "certificatePath": material_path(index[k]["certificate"]), "keyPath": material_path(index[k]["key"])}
    return out


def _context(pair: dict) -> ssl.SSLContext:
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(pair["certificatePath"], pair["keyPath"])
    return ctx


def _read_request(conn) -> Optional[bytes]:
    """The request's head and body (by Content-Length), or None when the client sent nothing complete."""
    data = b""
    while b"\r\n\r\n" not in data:
        chunk = conn.recv(65536)
        if not chunk:
            return None
        data += chunk
    head, rest = data.split(b"\r\n\r\n", 1)
    length = 0
    for line in head.split(b"\r\n")[1:]:
        k, _, v = line.partition(b":")
        if k.strip().lower() == b"content-length":
            length = int(v.strip())
    while len(rest) < length:
        chunk = conn.recv(65536)
        if not chunk:
            break
        rest += chunk
    return head + b"\r\n\r\n" + rest


def _close_notify(conn) -> None:
    """Over TLS, the server's `close_notify`, so that a body read to the end of the connection ends whole (D-3130);
    nothing for a plain connection."""
    if isinstance(conn, ssl.SSLSocket):
        try:
            conn.unwrap()
        except (OSError, ssl.SSLError):
            pass


def _reset(conn) -> None:
    """Closes the connection with a reset rather than an orderly close."""
    conn.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    conn.close()


def _bad_record(conn) -> None:
    """Over TLS, an application data record whose authentication fails, written beneath the TLS layer; then the
    connection closes. A plain connection is only closed."""
    if isinstance(conn, ssl.SSLSocket):
        raw = socket.socket(fileno=os.dup(conn.fileno()))
        try:
            raw.sendall(b"\x17\x03\x03\x00\x20" + b"\x5a" * 32)
            time.sleep(0.2)                      # the record arrives before the close does
        finally:
            raw.close()
    conn.close()


def _response(status: int, body: bytes = b"", headers=(), reason: str = "Scripted") -> bytes:
    out = f"HTTP/1.1 {status} {reason}\r\n".encode()
    for k, v in headers:
        out += f"{k}: {v}\r\n".encode("latin-1")
    out += f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()
    return out + body


class Scripted:
    """The listeners, each answering on threads of its own."""

    def __init__(self):
        m = material()
        self.contexts = {"http": None, "https": _context(m["server"]), "wrongName": _context(m["wrongName"]),
                         "untrusted": _context(m["untrusted"]), "other": None, "keep": None,
                         "keepTls": _context(m["server"])}
        self.contexts["https"].sni_callback = lambda sock, name, _: setattr(sock, "fortis_name", name)
        self.taken, self.taking = [], threading.Condition()      # the `other` listener's peers' ports, in order
        self.questions = set()                                   # those of `/seen-by-other`
        self.kept, self.keep_questions = [], set()               # the same for `keep` and `keepTls` together
        self.sockets: Dict[str, socket.socket] = {}
        self.ports: Dict[str, int] = {}
        for name in LISTENERS + ("other",) + KEEPING:
            s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            s.bind(("127.0.0.1", 0))
            s.listen(64)
            self.sockets[name], self.ports[name] = s, s.getsockname()[1]
        self.stopped = False
        for name in LISTENERS + ("other",) + KEEPING:
            threading.Thread(target=self._accept, args=(name,), daemon=True).start()

    def stop(self):
        self.stopped = True
        for s in self.sockets.values():
            try:
                s.close()
            except OSError:
                pass

    def _accept(self, name: str):
        s = self.sockets[name]
        while not self.stopped:
            try:
                conn, peer = s.accept()
            except OSError:
                return
            if name == "other" or name in KEEPING:
                with self.taking:
                    (self.taken if name == "other" else self.kept).append(peer[1])
                    self.taking.notify_all()
            serve = self._keep if name in KEEPING else self._serve
            threading.Thread(target=serve, args=(name, conn), daemon=True).start()

    def seen_by_other(self) -> int:
        """How many connections the `other` listener took before this call. Connections are taken in the order they
        were made, so once the one made here is taken, every earlier one has been counted."""
        with socket.create_connection(("127.0.0.1", self.ports["other"]), timeout=10) as own:
            port = own.getsockname()[1]
            with self.taking:
                self.questions.add(port)
                if not self.taking.wait_for(lambda: port in self.taken, timeout=10):
                    raise OSError("the `other` listener takes no connection")
                return sum(p not in self.questions for p in self.taken)

    def seen_by_keep(self) -> int:
        """How many connections `keep` and `keepTls` took before this call, as `seen_by_other` counts."""
        with socket.create_connection(("127.0.0.1", self.ports["keep"]), timeout=10) as own:
            port = own.getsockname()[1]
            with self.taking:
                self.keep_questions.add(port)
                if not self.taking.wait_for(lambda: port in self.kept, timeout=10):
                    raise OSError("the `keep` listener takes no connection")
                return sum(p not in self.keep_questions for p in self.kept)

    def _keep(self, name: str, conn):
        """Request after request on one connection (Platform 4.6.1)."""
        try:
            ctx = self.contexts[name]
            conn.settimeout(10)
            if ctx is not None:
                try:
                    conn = ctx.wrap_socket(conn, server_side=True)
                except (ssl.SSLError, OSError):
                    return
            drop_next = False
            while True:
                raw = _read_request(conn)
                if raw is None or drop_next:
                    return
                line = raw.split(b"\r\n", 1)[0].decode("latin-1")
                path = line.split(" ")[1].split("?", 1)[0]
                kept = b"HTTP/1.1 200 Kept\r\nContent-Length: 4\r\n\r\n"
                if path == "/keep-slow":
                    time.sleep(0.3)
                if path in ("/keep", "/keep-slow", "/keep-then-close", "/keep-drop-next"):
                    conn.sendall(kept + (b"" if line.startswith("HEAD ") else b"kept"))
                elif path == "/keep-echo":
                    echoed = raw.decode("utf-8", "replace").replace(f":{self.ports[name]}", ":PORT")
                    body = json.dumps({"raw": echoed}).encode()
                    conn.sendall(b"HTTP/1.1 200 Kept\r\nContent-Length: %d\r\n\r\n" % len(body) + body)
                elif path == "/keep-chunked":
                    conn.sendall(b"HTTP/1.1 200 Kept\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nkept\r\n0\r\n\r\n")
                elif path == "/keep-close":
                    conn.sendall(b"HTTP/1.1 200 Kept\r\nContent-Length: 4\r\nConnection: close\r\n\r\nkept")
                    return
                elif path == "/keep-eof":
                    conn.sendall(b"HTTP/1.1 200 Kept\r\n\r\nkept")
                    _close_notify(conn)
                    return
                elif path == "/keep-http10":
                    conn.sendall(b"HTTP/1.0 200 Kept\r\nContent-Length: 4\r\n\r\nkept")
                elif path == "/keep-alive-1":
                    conn.sendall(b"HTTP/1.1 200 Kept\r\nKeep-Alive: timeout=1\r\nContent-Length: 4\r\n\r\nkept")
                else:
                    conn.sendall(_response(404, b"not found"))
                    return
                if path == "/keep-then-close":
                    return
                drop_next = path == "/keep-drop-next"
        except (OSError, ssl.SSLError):
            pass
        finally:
            try:
                conn.close()
            except OSError:
                pass

    def _serve(self, name: str, conn):
        try:
            conn.settimeout(2)                   # a client that sends no request (TLS to the plain listener) is dropped
            ctx = self.contexts[name]
            if ctx is not None:
                try:
                    conn = ctx.wrap_socket(conn, server_side=True)
                except (ssl.SSLError, OSError):
                    return                       # the client refused the certificate
            raw = _read_request(conn)
            if raw is None:
                return
            conn.settimeout(10)
            self._answer(name, conn, raw)
        except (OSError, ssl.SSLError):
            pass
        finally:
            try:
                conn.close()
            except OSError:
                pass

    def _answer(self, name: str, conn, raw: bytes):
        port = self.ports[name]
        line = raw.split(b"\r\n", 1)[0].decode("latin-1")
        method, target = line.split(" ")[0], line.split(" ")[1]
        path = target.split("?", 1)[0]
        parts = path.strip("/").split("/")
        scheme = "http" if name in ("http", "other") else "https"
        send = conn.sendall
        if path == "/echo":
            echoed = raw.decode("utf-8", "replace").replace(f":{port}", ":PORT")
            send(_response(200, json.dumps({"raw": echoed}).encode(), [("Content-Type", "application/json")]))
        elif parts[0] == "status" and len(parts) == 2:
            send(_response(int(parts[1]), f"status {parts[1]}".encode()))
        elif parts[0] == "redirect" and len(parts) == 3:
            code, n = int(parts[1]), int(parts[2])
            if n == 0:
                echoed = raw.decode("utf-8", "replace").replace(f":{port}", ":PORT")
                send(_response(200, json.dumps({"raw": echoed}).encode(), [("Content-Type", "application/json")]))
            else:
                send(_response(code, b"", [("Location", f"/redirect/{code}/{n - 1}")]))
        elif path == "/redirect-absolute":
            send(_response(302, b"", [("Location", f"{scheme}://127.0.0.1:{port}/echo")]))
        elif path == "/redirect-other-origin":
            send(_response(302, b"", [("Location", f"{scheme}://localhost:{port}/echo")]))
        elif path == "/redirect-insecure":
            send(_response(302, b"", [("Location", f"http://127.0.0.1:{self.ports['http']}/echo")]))
        elif path == "/redirect-external":
            send(_response(302, b"", [("Location", "http://example.invalid/")]))
        elif path == "/redirect-to-other":
            send(_response(307, b"", [("Location", f"http://localhost:{self.ports['other']}/echo")]))
        elif path == "/seen-by-other":
            send(_response(200, str(self.seen_by_other()).encode()))
        elif path == "/keep-count":
            send(_response(200, str(self.seen_by_keep()).encode()))
        elif path == "/sni":
            send(_response(200, (getattr(conn, "fortis_name", None) or "-").encode()))
        elif path == "/redirect-loop":
            send(_response(302, b"", [("Location", "/redirect-loop")]))
        elif path == "/redirect-bad":
            send(_response(302, b"", [("Location", "ftp://127.0.0.1/x")]))
        elif path == "/no-location":
            send(_response(302, b"moved, nowhere"))
        elif parts[0] == "big" and len(parts) == 2:
            send(_response(200, b"x" * int(parts[1])))
        elif path == "/chunked":
            send(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                 b"7\r\nhello, \r\n5;ext=1\r\nworld\r\n0\r\nX-Trailer: t\r\n\r\n")
        elif parts[0] == "chunked-big" and len(parts) == 2:
            n = int(parts[1])
            out = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            while n > 0:
                k = min(n, 1000)
                out += f"{k:x}\r\n".encode() + b"x" * k + b"\r\n"
                n -= k
            send(out + b"0\r\n\r\n")
        elif path == "/chunked-wrap":
            send(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n1\r\nZ\r\nffffffffffffffff\r\n")
            for _ in range(64):
                send(b"B" * 65536)
        elif path == "/eof":
            send(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nto the end")
            _close_notify(conn)
        elif path == "/eof-unnotified":
            send(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nto the end")
        elif path == "/eof-reset":
            send(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nto the")
            _reset(conn)
        elif path == "/eof-bad-record":
            send(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nto the")
            _bad_record(conn)
        elif path == "/slow":
            time.sleep(2)
            send(_response(200, b"late"))
        elif path == "/slow-body":
            send(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n")
            for _ in range(10):
                time.sleep(0.4)
                send(b"s")
        elif path == "/bad-status":
            send(b"HTTP/1.1 abc OK\r\nContent-Length: 0\r\n\r\n")
        elif path == "/bad-header":
            send(b"HTTP/1.1 200 OK\r\nNo colon here\r\nContent-Length: 0\r\n\r\n")
        elif path == "/many-headers":
            send(b"HTTP/1.1 200 OK\r\n" + b"".join(f"X-H{i}: {i}\r\n".encode() for i in range(101))
                 + b"Content-Length: 0\r\n\r\n")
        elif path == "/latin1":
            send(_response(200, b"caf\xe9"))
        elif path == "/continue":
            send(b"HTTP/1.1 100 Continue\r\n\r\n" + _response(200, b"after continue"))
        elif path == "/headers":
            send(_response(200, b"", [("Set-Cookie", "a=1"), ("Set-Cookie", "b=2"), ("X-Empty", "")]))
        elif path == "/no-content":
            send(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        elif path == "/conflicting-length":
            send(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\nabc")
        elif path == "/close":
            return
        else:
            send(_response(404, b"not found"))


def main() -> int:
    server = Scripted()
    print(json.dumps(server.ports), flush=True)
    done = threading.Event()

    def watch():
        sys.stdin.read()
        done.set()

    threading.Thread(target=watch, daemon=True).start()
    done.wait(600)
    server.stop()
    return 0


if __name__ == "__main__":
    sys.exit(main())
