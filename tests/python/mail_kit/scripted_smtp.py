"""The scripted SMTP server the mail kit's session tests talk to (Platform 4.7; X-1419).

It takes one connection on loopback and follows a script, one step after another, recording every line the client
sends; tests/cases/mail/smtp.json gives a script for each case. The material for TLS is the HTTP client's,
tests/fixtures/tls/material.json: `server` (the test authority's certificate for 127.0.0.1 and localhost),
`wrongName` (signed for other.test only) and `untrusted` (self-signed). A step is one of:

    send TEXT        the text, then CR LF (`\\r\\n` inside TEXT ends a line of its own)
    raw TEXT         the text as it is, with no CR LF added
    read             one line from the client, recorded without its CR LF
    data             the message the client sends after DATA, up to and without its final `.` line, recorded whole
    tls NAME         TLS from here on, presenting the certificate NAME (`server`, `wrongName` or `untrusted`)
    sni              records `SNI ` and the server name the client's TLS handshake sent, or `SNI -` without one
    sleep MS         nothing for MS milliseconds
    close            the connection closed

The script ends early when the client closes the connection or sends nothing for ten seconds. What was recorded is
`sent`, the lines in order (a message recorded by `data` is one entry).

Run as a script with a case's name, it prints one JSON line, `{"port": port}`, takes one connection, and prints
`{"sent": [...]}` when the script ends; it stops after a minute at most. With `--program NAME` it serves a row of
tests/cases/mail/smtp_programs.json, whose `scripts` are one for each connection the program makes, in order, and stops
after two minutes at most."""
from __future__ import annotations

import json
import os
import socket
import ssl
import sys
import threading
import time
from typing import List, Optional

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
MATERIAL = os.path.join(ROOT, "tests", "fixtures", "tls", "material.json")
CASES = os.path.join(ROOT, "tests", "cases", "mail", "smtp.json")


def material_path(name: str) -> str:
    return os.path.join(os.path.dirname(MATERIAL), name)


def authority() -> str:
    """The test authority's certificate (PEM), which a mailer under test trusts."""
    with open(MATERIAL, encoding="utf-8") as f:
        index = json.load(f)
    with open(material_path(index["authority"]), encoding="utf-8") as f:
        return f.read()


def context(name: str) -> ssl.SSLContext:
    with open(MATERIAL, encoding="utf-8") as f:
        index = json.load(f)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(material_path(index[name]["certificate"]), material_path(index[name]["key"]))
    return ctx


class Session:
    """Scripts for connections taken one after another, each served once its client connects: `script` for one
    connection, or `scripts` for several, in the order they come."""

    def __init__(self, script: Optional[List[str]] = None, scripts: Optional[List[List[str]]] = None):
        self.scripts = [list(s) for s in scripts] if scripts is not None else [list(script or [])]
        self.sent: List[str] = []
        self.server_name: Optional[str] = None
        self.done = threading.Event()
        self.listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(len(self.scripts))
        self.port = self.listener.getsockname()[1]
        threading.Thread(target=self._serve_all, daemon=True).start()

    def result(self, wait: float = 30.0) -> dict:
        self.done.wait(wait)
        return {"sent": list(self.sent)}

    def _serve_all(self):
        try:
            for script in self.scripts:
                self._serve(script)
        finally:
            try:
                self.listener.close()
            except OSError:
                pass
            self.done.set()

    def _serve(self, script: List[str]):
        conn = None
        try:
            self.listener.settimeout(30)
            conn, _ = self.listener.accept()
            conn.settimeout(10)
            buf = b""
            for step in script:
                verb, _, arg = step.partition(" ")
                if verb == "send":
                    conn.sendall(arg.replace("\\r\\n", "\r\n").encode("utf-8") + b"\r\n")
                elif verb == "raw":
                    conn.sendall(arg.replace("\\r\\n", "\r\n").replace("\\n", "\n").encode("utf-8"))
                elif verb == "read":
                    line, buf = self._line(conn, buf)
                    if line is None:
                        return
                    self.sent.append(line)
                elif verb == "data":
                    body, buf = self._data(conn, buf)
                    if body is None:
                        return
                    self.sent.append(body)
                elif verb == "tls":
                    ctx = context(arg)
                    ctx.sni_callback = lambda _sock, name, _ctx: setattr(self, "server_name", name)
                    conn = ctx.wrap_socket(conn, server_side=True)
                    conn.settimeout(10)
                elif verb == "sni":
                    self.sent.append(f"SNI {self.server_name or '-'}")
                elif verb == "sleep":
                    time.sleep(int(arg) / 1000)
                elif verb == "close":
                    return
        except (OSError, ssl.SSLError):
            pass
        finally:
            try:
                if conn is not None:
                    conn.close()
            except OSError:
                pass

    @staticmethod
    def _more(conn, buf: bytes) -> Optional[bytes]:
        chunk = conn.recv(65536)
        return None if not chunk else buf + chunk

    def _line(self, conn, buf: bytes):
        while b"\r\n" not in buf:
            more = self._more(conn, buf)
            if more is None:
                return None, buf
            buf = more
        line, rest = buf.split(b"\r\n", 1)
        return line.decode("utf-8", "replace"), rest

    def _data(self, conn, buf: bytes):
        while not (buf.startswith(b".\r\n") or b"\r\n.\r\n" in buf):
            more = self._more(conn, buf)
            if more is None:
                return None, buf
            buf = more
        if buf.startswith(b".\r\n"):
            return "", buf[3:]
        body, rest = buf.split(b"\r\n.\r\n", 1)
        return body.decode("utf-8", "replace") + "\r\n", rest


def scripts_of(table: str, name: str) -> List[List[str]]:
    """A row's scripts: a session case's one `script`, or a program's `scripts`, one for each connection it makes."""
    with open(table, encoding="utf-8") as f:
        for row in json.load(f):
            if row["name"] == name:
                return row["input"]["scripts"] if "scripts" in row["input"] else [row["input"]["script"]]
    raise SystemExit(f"no case {name}")


if __name__ == "__main__":
    # `scripted_smtp.py NAME` serves a row of smtp.json, `scripted_smtp.py --program NAME` one of smtp_programs.json
    program = sys.argv[1] == "--program"
    table = os.path.join(os.path.dirname(CASES), "smtp_programs.json") if program else CASES
    session = Session(scripts=scripts_of(table, sys.argv[-1]))
    print(json.dumps({"port": session.port}), flush=True)
    print(json.dumps(session.result(120.0 if program else 60.0)), flush=True)
