"""The scripted PostgreSQL server the clients' wire tests talk to (X-1407).

It plays tests/cases/data/postgres_wire.json: a connection's startup message names its row by the user, and the
server answers by that row's `steps`, after reading the startup message (and, before it, an `SSLRequest`, which the
`tls` listener answers `S` and the `plain` listener `N`). Every connection of a row plays the steps again. It records
what each connection sent, as one line per frontend message (`summary`), and gives the record of a row's last
connection on its `control` listener, so both clients (fortis-runtime's and interpreter/postgres.py) are held to the
same bytes. It writes its answers byte by byte, so it can send what no well-behaved server would.

Steps (each a list whose first item names it):
    ["welcome"]                 AuthenticationOk, server_version 17.2, BackendKeyData, ReadyForQuery, then the answer
                                to the client's `SET lock_timeout`
    ["welcome_from", v]         the same with server_version v
    ["auth", code, *strings]    an Authentication message: its code, then each string NUL-terminated (a SASL list)
    ["md5"]                     AuthenticationMD5Password with a fixed salt
    ["scram", password, mode, *mechanisms]
                                a SCRAM-SHA-256 exchange for `password` (salt and nonce fixed), offering
                                `mechanisms` (SCRAM-SHA-256 alone by default); `mode` is `good`,
                                `bad_signature` (a wrong server signature), `skip_final` (AuthenticationOk without
                                SASLFinal) or `wrong_nonce` (a server first that does not continue the client's nonce)
    ["scram_iterations", password, count]
                                the `good` exchange, its server first naming `count` iterations; a client that refuses
                                the count sends no SASLResponse, and the server reads to the end
    ["read"]                    reads one frontend message
    ["ok"]                      AuthenticationOk
    ["param", name, value]      ParameterStatus
    ["key"]                     BackendKeyData (pid 7, secret 9)
    ["ready", status]           ReadyForQuery
    ["notice"]                  NoticeResponse
    ["error", sqlstate]         ErrorResponse (severity ERROR, a message that names a secret value: never shown)
    ["raw", hex]                bytes as they are
    ["close"]                   closes the connection
    ["statement", answer...]    reads frontend messages to Sync (a simple Query instead closes the connection),
                                then answers each with ParseComplete, BindComplete, and then the answer's items:
                                ["columns", [name, oid]...], ["row", text-or-null...], ["complete", tag],
                                ["error", sqlstate], ["nodata"]; then ReadyForQuery (status `I`, or the answer's
                                ["status", s])
    ["query", answer...]        reads one simple Query and answers like `statement`, without Parse and Bind
    ["hang"]                    reads messages and answers none until a CancelRequest for this connection arrives,
                                then answers ErrorResponse 57014 and ReadyForQuery; ["hang_deaf"] never answers, and
                                reads until the client closes the connection
    ["end"]                     reads until Terminate or the connection closes

Run as a script, it prints one JSON line, `{"plain": port, "tls": port, "control": port}`, then serves until its
standard input closes, or for ten minutes at most. On `control`, a line holding a row's name is answered with one JSON
line: the record of that row's last connection, a list of summaries, or null."""
from __future__ import annotations

import base64
import hashlib
import hmac
import json
import os
import socket
import ssl
import struct
import sys
import threading
import time
from typing import Dict, List, Optional

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
TABLE = os.path.join(ROOT, "tests", "cases", "data", "postgres_wire.json")
TLS = os.path.join(ROOT, "tests", "fixtures", "tls")
SALT = base64.b64decode("W22ZaJ0SNY7soEsUEjb6gQ==")
SERVER_NONCE = "%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0"
ITERATIONS = 4096


def message(kind: bytes, body: bytes = b"") -> bytes:
    return kind + struct.pack("!i", len(body) + 4) + body


def cstr(s: str) -> bytes:
    return s.encode() + b"\0"


class Lost(Exception):
    pass


class Connection:
    def __init__(self, server: "Scripted", sock: socket.socket, tls_listener: bool):
        self.server, self.sock, self.tls_listener = server, sock, tls_listener
        self.record: List[str] = []
        self.key = None
        self.closed = threading.Event()

    def recv_exact(self, n: int) -> bytes:
        data = b""
        while len(data) < n:
            chunk = self.sock.recv(n - len(data))
            if not chunk:
                raise Lost()
            data += chunk
        return data

    def send(self, data: bytes) -> None:
        self.sock.sendall(data)

    def read(self) -> tuple:
        kind = self.recv_exact(1)
        (length,) = struct.unpack("!i", self.recv_exact(4))
        body = self.recv_exact(length - 4)
        self.record.append(summary(kind, body))
        if kind == b"X":
            raise Lost()
        return kind, body

    def startup(self) -> Optional[dict]:
        """The startup message's parameters, after any SSLRequest; None for a cancel request (handled here)."""
        while True:
            (length,) = struct.unpack("!i", self.recv_exact(4))
            body = self.recv_exact(length - 4)
            (code,) = struct.unpack("!i", body[:4])
            if code == 80877103:
                self.record.append("SSLRequest")
                if self.tls_listener:
                    self.send(b"S")
                    self.sock = self.server.context.wrap_socket(self.sock, server_side=True)
                else:
                    self.send(b"N")
                continue
            if code == 80877102:
                pid, secret = struct.unpack("!ii", body[4:12])
                self.server.cancel(pid, secret)
                return None
            parts = body[4:].split(b"\0")
            params = dict(zip([p.decode() for p in parts[0::2]], [p.decode() for p in parts[1::2]]))
            params.pop("", None)
            self.record.append("startup " + " ".join(f"{k}={v}" for k, v in params.items()))
            return params

    def play(self, steps: list) -> None:
        for step in steps:
            name, args = step[0], step[1:]
            getattr(self, "do_" + name)(*args)

    def do_welcome(self):
        self.do_welcome_from("17.2")

    def do_welcome_from(self, version):
        self.do_ok()
        self.do_param("server_version", version)
        self.do_key()
        self.do_ready("I")
        self.do_query(["complete", "SET"])

    def do_auth(self, code, *strings):
        self.send(message(b"R", struct.pack("!i", code) + b"".join(cstr(s) for s in strings) + (b"\0" if strings else b"")))

    def do_md5(self):
        self.send(message(b"R", struct.pack("!i", 5) + b"\x01\x02\x03\x04"))

    def do_scram(self, password, mode, *mechanisms, iterations=ITERATIONS):
        self.do_auth(10, *(mechanisms or ("SCRAM-SHA-256",)))
        kind, body = self.read()
        mechanism, _, rest = body.partition(b"\0")
        (length,) = struct.unpack("!i", rest[:4])
        first = rest[4:4 + length].decode()
        bare = first.split(",", 2)[2]
        client_nonce = bare.split("r=", 1)[1]
        nonce = ("x" if mode == "wrong_nonce" else client_nonce) + SERVER_NONCE
        server_first = f"r={nonce},s={base64.b64encode(SALT).decode()},i={iterations}"
        self.send(message(b"R", struct.pack("!i", 11) + server_first.encode()))
        if mode == "wrong_nonce":
            self.end()
            return
        kind, body = self.read()
        final = body.decode()
        without_proof, _, proof = final.rpartition(",p=")
        salted = hashlib.pbkdf2_hmac("sha256", password.encode(), SALT, iterations)
        client_key = hmac.new(salted, b"Client Key", hashlib.sha256).digest()
        stored_key = hashlib.sha256(client_key).digest()
        auth = f"{bare},{server_first},{without_proof}".encode()
        signature = hmac.new(stored_key, auth, hashlib.sha256).digest()
        recovered = bytes(a ^ b for a, b in zip(base64.b64decode(proof), signature))
        if hashlib.sha256(recovered).digest() != stored_key:
            self.do_error("28P01")
            raise Lost()
        server_key = hmac.new(salted, b"Server Key", hashlib.sha256).digest()
        server_signature = hmac.new(server_key, auth, hashlib.sha256).digest()
        if mode == "bad_signature":
            server_signature = bytes(b ^ 1 for b in server_signature)
        if mode != "skip_final":
            self.send(message(b"R", struct.pack("!i", 12) + b"v=" + base64.b64encode(server_signature)))

    def do_scram_iterations(self, password, count):
        self.do_scram(password, "good", iterations=count)

    def do_read(self):
        self.read()

    def do_ok(self):
        self.send(message(b"R", struct.pack("!i", 0)))

    def do_param(self, name, value):
        self.send(message(b"S", cstr(name) + cstr(value)))

    def do_key(self):
        with self.server.lock:
            self.server.next_pid += 1
            self.key = (self.server.next_pid, 9)
            self.server.keys[self.key] = self
        self.send(message(b"K", struct.pack("!ii", *self.key)))

    def do_ready(self, status):
        self.send(message(b"Z", status.encode()))

    def do_notice(self):
        self.send(message(b"N", b"SNOTICE\0C00000\0Mrelation \"secret_value\" already exists, skipping\0\0"))

    def do_error(self, sqlstate):
        self.send(message(b"E", b"SERROR\0VERROR\0C" + sqlstate.encode() + b"\0Mvalue secret_value is wrong\0\0"))

    def do_raw(self, hexed):
        self.send(bytes.fromhex(hexed))

    def do_close(self):
        raise Lost()

    def answer(self, items, parsed: bool):
        out = b""
        if parsed:
            out += message(b"1") + message(b"2")
        status = "I"
        failed = False
        for item in items:
            k = item[0]
            if failed and k != "status":
                continue
            if k == "columns":
                cols = b"".join(cstr(n) + struct.pack("!ihihih", 0, 0, oid, -1, -1, 0) for n, oid in item[1:])
                out += message(b"T", struct.pack("!h", len(item) - 1) + cols)
            elif k == "row":
                cells = b"".join(struct.pack("!i", -1) if v is None else struct.pack("!i", len(v.encode())) + v.encode() for v in item[1:])
                out += message(b"D", struct.pack("!h", len(item) - 1) + cells)
            elif k == "complete":
                out += message(b"C", cstr(item[1]))
            elif k == "nodata":
                out += message(b"n")
            elif k == "notice":
                out += message(b"N", b"SNOTICE\0C00000\0Msecret_value\0\0")
            elif k == "error":
                out += message(b"E", b"SERROR\0VERROR\0C" + item[1].encode() + b"\0Msecret_value\0\0")
                failed = True
            elif k == "status":
                status = item[1]
        self.send(out + message(b"Z", status.encode()))

    def do_statement(self, *items):
        while True:
            kind, _ = self.read()
            if kind == b"S":
                break
            if kind == b"Q":            # a client off the row's script fails, never waits for an answer
                raise Lost()
        self.answer(items, True)

    def do_query(self, *items):
        kind, _ = self.read()
        if kind != b"Q":
            raise Lost()
        self.answer(items, False)

    def do_hang(self):
        while True:
            kind, _ = self.read()
            if kind in (b"S", b"Q"):
                break
        if self.server.cancelled.wait_for(self, 10):
            self.answer([["error", "57014"]], False)

    def do_hang_deaf(self):
        self.end()

    def do_end(self):
        self.end()

    def end(self):
        while True:
            self.read()


def summary(kind: bytes, body: bytes) -> str:
    """One frontend message as a line: its type and what it carries, a SCRAM nonce and proof masked."""
    k = kind.decode()
    if k == "p":
        if body.startswith(b"SCRAM-SHA-256\0"):
            first = body[len("SCRAM-SHA-256\0") + 4:].decode()
            return "p SASLInitialResponse SCRAM-SHA-256 " + first.split("r=")[0] + "r=<nonce>"
        if body.startswith(b"c="):
            return "p SASLResponse " + body.decode().split(",r=")[0] + ",r=<nonce>,p=<proof>"
        return "p password " + body.rstrip(b"\0").decode()
    if k == "Q":
        return "Q " + body.rstrip(b"\0").decode()
    if k == "P":
        name, rest = body.split(b"\0", 1)
        sql, rest = rest.split(b"\0", 1)
        (n,) = struct.unpack("!h", rest[:2])
        oids = struct.unpack("!" + "I" * n, rest[2:2 + 4 * n])
        return f"Parse {sql.decode()} {list(oids)}"
    if k == "B":
        portal, rest = body.split(b"\0", 1)
        statement, rest = rest.split(b"\0", 1)
        (nf,) = struct.unpack("!h", rest[:2])
        rest = rest[2 + 2 * nf:]
        (n,) = struct.unpack("!h", rest[:2])
        rest = rest[2:]
        values = []
        for _ in range(n):
            (length,) = struct.unpack("!i", rest[:4])
            if length < 0:
                values.append(None)
                rest = rest[4:]
            else:
                values.append(rest[4:4 + length].decode())
                rest = rest[4 + length:]
        return "Bind " + json.dumps(values, ensure_ascii=False)
    if k == "D":
        return "Describe " + body[:1].decode()
    if k == "E":
        return "Execute"
    if k == "S":
        return "Sync"
    if k == "X":
        return "Terminate"
    return k + " " + body.hex()


class Cancelled:
    def __init__(self):
        self.done, self.cond = set(), threading.Condition()

    def add(self, conn):
        with self.cond:
            self.done.add(id(conn))
            self.cond.notify_all()

    def wait_for(self, conn, seconds):
        with self.cond:
            return self.cond.wait_for(lambda: id(conn) in self.done, seconds)


class Scripted:
    def __init__(self):
        with open(TABLE, encoding="utf-8") as f:
            self.rows = {r["name"]: r for r in json.load(f)}
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.load_cert_chain(os.path.join(TLS, "server.pem"), os.path.join(TLS, "server.key"))
        self.lock = threading.Lock()
        self.keys: Dict[tuple, Connection] = {}
        self.next_pid = 100
        self.connections: Dict[str, Connection] = {}
        self.cancelled = Cancelled()
        self.sockets, self.ports = {}, {}
        for name in ("plain", "tls", "control"):
            s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            s.bind(("127.0.0.1", 0))
            s.listen(64)
            self.sockets[name], self.ports[name] = s, s.getsockname()[1]
        for name in ("plain", "tls", "control"):
            threading.Thread(target=self.accept, args=(name,), daemon=True).start()

    def cancel(self, pid, secret):
        conn = self.keys.get((pid, secret))
        if conn is not None:
            self.cancelled.add(conn)

    def accept(self, name):
        s = self.sockets[name]
        while True:
            try:
                sock, _ = s.accept()
            except OSError:
                return
            target = self.control if name == "control" else self.serve
            threading.Thread(target=target, args=(sock, name == "tls"), daemon=True).start()

    def control(self, sock, _tls):
        with sock:
            data = b""
            while not data.endswith(b"\n"):
                chunk = sock.recv(4096)
                if not chunk:
                    return
                data += chunk
            with self.lock:
                conn = self.connections.get(data.decode().strip())
            if conn is not None:
                conn.closed.wait(5)
            sock.sendall((json.dumps(None if conn is None else conn.record) + "\n").encode())

    def serve(self, sock, tls):
        conn = Connection(self, sock, tls)
        user = None
        try:
            params = conn.startup()
            if params is None:
                return
            user = params.get("user")
            row = self.rows.get(user)
            if row is None:
                conn.do_error("28000")
                return
            with self.lock:
                self.connections[user] = conn
            conn.play(row["input"]["steps"])
            conn.end()
        except (Lost, OSError, ssl.SSLError, struct.error, ValueError):
            pass
        finally:
            try:
                conn.sock.close()
            except OSError:
                pass
            conn.closed.set()


def main():
    server = Scripted()
    print(json.dumps(server.ports), flush=True)
    stop = threading.Event()

    def watch():
        sys.stdin.read()
        stop.set()
    threading.Thread(target=watch, daemon=True).start()
    stop.wait(600)


if __name__ == "__main__":
    main()
