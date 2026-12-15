"""Platform 4.6, 8.3 (v0.3 R6; X-940): the HTTP client's transport, interpreter/http_client.py, against
tests/cases/http/client.json and the scripted server (scripted_server.py). fortis-runtime's client.rs runs the same
table (compiler/crates/fortis-runtime/tests/client.rs), so the two send the same bytes and read every response alike.

A row's input is one call: `client` gives its settings (`timeoutMs`, `maxBody`, `maxRedirects`, `idleTimeoutMs` and
`maxConnections` (X-1420), `trust` for the test authority, `trustText` for other PEM text, `loopback` for a test's `Network`, `base` for a running server's client on
the plain listener, `hosts` for the lists `allowHosts` narrowed its `Network` to, one after another), then `method`, `target`, `headers` (name and value pairs) and `body`. In `target`, `{http}`,
`{https}`, `{wrongName}` and `{untrusted}` are the scripted listeners' URLs on 127.0.0.1, `{httpsLocalhost}` and
`{httpLocalhost}` the same on `localhost`, `{other}` and `{otherLocalhost}` the second plain server by its two hosts,
`{httpPort}`, `{httpsPort}`, `{wrongNamePort}`, `{untrustedPort}` and `{otherPort}` the listeners' ports, and `{closed}`
a port nothing listens on. The expectation is the response
(`status`, every header in order, `body`, where the echo writes its port `PORT`) or the call's `failure` code.

Run as a script with `--observe NAME`, it prints what the transport gives for that row."""
import json
import socket
import sys
import unittest

from support import read_cases, table_tests
from interpreter import egress, http_client
from http_kit import scripted_server

SERVER = None


def server() -> scripted_server.Scripted:
    global SERVER
    if SERVER is None:
        SERVER = scripted_server.Scripted()
    return SERVER


def closed_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def fill(text: str, ports: dict, closed: int) -> str:
    for name in scripted_server.LISTENERS:
        scheme = "http" if name == "http" else "https"
        text = text.replace("{" + name + "}", f"{scheme}://127.0.0.1:{ports[name]}")
    text = text.replace("{httpsLocalhost}", f"https://localhost:{ports['https']}")
    text = text.replace("{httpLocalhost}", f"http://localhost:{ports['http']}")
    text = text.replace("{other}", f"http://127.0.0.1:{ports['other']}")
    text = text.replace("{otherLocalhost}", f"http://localhost:{ports['other']}")
    for name in scripted_server.LISTENERS + ("other",):
        text = text.replace("{" + name + "Port}", str(ports[name]))
    return text.replace("{closed}", str(closed))


def call(case_input: dict) -> dict:
    """The row's call, in the expectation's form; a failure with its `payload`, which client.json does not compare."""
    ports, closed = server().ports, closed_port()
    c = case_input.get("client", {})
    hosts = None
    for texts in c.get("hosts", []):
        hosts = egress.narrow(hosts, texts)
    settings = http_client.Settings(
        base=f"http://127.0.0.1:{ports['http']}" if c.get("base") else None,
        loopback=c.get("loopback", False),
        timeout_ns=c.get("timeoutMs", 30_000) * 1_000_000,
        max_body=c.get("maxBody", http_client.DEFAULT_MAX_BODY),
        max_redirects=c.get("maxRedirects", http_client.DEFAULT_MAX_REDIRECTS),
        max_connections=c.get("maxConnections", http_client.DEFAULT_MAX_CONNECTIONS),
        idle_timeout_ns=c.get("idleTimeoutMs", http_client.DEFAULT_IDLE_TIMEOUT_NS // 1_000_000) * 1_000_000)
    try:
        trust = []
        if c.get("trust"):
            trust.append(http_client.check_trust(scripted_server.material()["authority"]))
        if "trustText" in c:
            trust.append(http_client.check_trust(c["trustText"]))
        settings = http_client.Settings(**{**settings.__dict__, "trust": tuple(trust), "hosts": hosts})
        status, headers, body = http_client.request(settings, case_input["method"], fill(case_input["target"], ports, closed),
                                                    [tuple(h) for h in case_input.get("headers", [])],
                                                    case_input.get("body", ""))
    except http_client.Refused as r:
        return {"failure": r.code, "payload": r.payload}
    return {"status": status, "headers": [[k, v] for k, v in headers], "body": body}


class Client(unittest.TestCase):
    pass


def _row(self, case_input, expect):
    got = call(case_input)
    got.pop("payload", None)
    self.assertEqual(got, expect)


table_tests(Client, "http/client.json", _row)


class Hosts(unittest.TestCase):
    """D-1061, X-1359: the calls of a client whose `Network` was narrowed, tests/cases/http/client_hosts.json. A row
    expects a response's `status` (and its `body`, when the row gives one) or a `failure` and the `host` it names, and
    `other`, how many connections the second server took meanwhile: none for a host that was refused."""


def _hosts_row(self, case_input, expect):
    before = server().seen_by_other()
    got = call(case_input)
    seen = {"other": server().seen_by_other() - before}
    if "failure" in got:
        seen["failure"] = got["failure"]
        if "host" in got["payload"]:
            seen["host"] = got["payload"]["host"]
            self.assertEqual(list(got["payload"]), ["host"])
    else:
        seen.update({k: got[k] for k in ("status", "body") if k in expect})
    want = {k: fill(v, server().ports, 0) if k == "host" else v for k, v in expect.items()}
    self.assertEqual(seen, want)


table_tests(Hosts, "http/client_hosts.json", _hosts_row)


class Urls(unittest.TestCase):
    def test_r6_a_url_is_absolute_http_or_https(self):
        u = http_client.parse_url("HTTPS://Example.COM/a?b=1#frag")
        self.assertEqual((u.scheme, u.host, u.port, u.target), ("https", "example.com", 443, "/a?b=1"))
        self.assertEqual(u.authority(), "example.com")
        self.assertEqual(http_client.parse_url("http://[::1]:8080").authority(), "[::1]:8080")
        self.assertEqual(http_client.parse_url("http://h?q").target, "/?q")
        for bad in ("", "/a", "a", "ftp://h/", "http:/h", "http://", "http://u@h/", "http://h:0/", "http://h:65536/",
                    "http://h:x/", "http://a..b/", "http://-h/", "http://h /", "http://[zz]/", "http://h/\x00"):
            with self.assertRaises(http_client.Refused, msg=bad):
                http_client.parse_url(bad)

    def test_r6_a_reference_resolves_against_the_current_url(self):
        base = http_client.parse_url("http://h:81/a/b?c")
        self.assertEqual(http_client.parse_url("/x", base).text(), "http://h:81/x")
        self.assertEqual(http_client.parse_url("x?y", base).text(), "http://h:81/a/x?y")
        self.assertEqual(http_client.parse_url("?z", base).text(), "http://h:81/a/b?z")
        self.assertEqual(http_client.parse_url("//g/p", base).text(), "http://g/p")
        self.assertEqual(http_client.parse_url("https://g:443/", base).text(), "https://g/")

    def test_r6_only_loopback_hosts_are_loopback(self):
        for host in ("localhost", "127.0.0.1", "127.9.9.9", "::1"):
            self.assertTrue(http_client.loopback_host(host), host)
        for host in ("example.com", "10.0.0.1", "0.0.0.0", "localhost.example"):
            self.assertFalse(http_client.loopback_host(host), host)

    def test_r6_the_request_bytes(self):
        url = http_client.parse_url("http://h:8/p?q")
        self.assertEqual(http_client.request_bytes("POST", url, [("X-A", "1")], b"{}", False),
                         b"POST /p?q HTTP/1.1\r\nHost: h:8\r\nX-A: 1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
        self.assertEqual(http_client.request_bytes("GET", http_client.parse_url("https://h/"), [], b"", False),
                         b"GET / HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
        self.assertEqual(http_client.request_bytes("GET", http_client.parse_url("https://h/"), [], b""),
                         b"GET / HTTP/1.1\r\nHost: h\r\n\r\n")


class Certificates(unittest.TestCase):
    def test_d2349_the_common_name_names_no_host(self):
        """A certificate names its hosts in its subjectAltName alone, as rustls reads them for the VM and native code."""
        from unittest import mock
        made = []

        class Stopped(Exception):
            pass

        real = http_client.ssl.create_default_context

        def recorded():
            made.append(real())
            return made[-1]
        deadline = mock.Mock()
        deadline.left.side_effect = [5.0, Stopped()]
        with mock.patch.object(http_client.ssl, "create_default_context", recorded), mock.patch.object(http_client.ssl.SSLContext, "wrap_socket", side_effect=Stopped()):
            with self.assertRaises(Stopped):
                http_client._tls(mock.Mock(), http_client.parse_url("https://localhost/", None), http_client.Settings(), deadline)
        self.assertEqual([(c.check_hostname, c.hostname_checks_common_name) for c in made], [(True, False)])


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--observe":
        row = next(r for r in read_cases("http/client.json") if r["name"] == sys.argv[2])
        print(json.dumps(call(row["input"]), indent=1, ensure_ascii=False))
    else:
        unittest.main()

class RequestDeadline(unittest.TestCase):
    def test_an_expired_request_sends_nothing(self):
        import time
        from interpreter import request_limits
        with request_limits.activate(time.monotonic_ns()-1):
            with self.assertRaises(http_client.Refused) as error:
                http_client.request(http_client.Settings(loopback=True),'GET','http://127.0.0.1:1/',[],'')
            self.assertEqual(error.exception.code,'http.timeout')

    def test_remaining_request_time_caps_the_client(self):
        import time
        from interpreter import request_limits
        started=time.monotonic()
        with request_limits.activate(time.monotonic_ns()+100_000_000):
            self.assertEqual(call({'method':'GET','target':'{http}/slow'}),{'failure':'http.timeout','payload':{'host':f"127.0.0.1:{server().ports['http']}"}})
        self.assertLess(time.monotonic()-started,1.5)


def privacy(test, data, expect):
    with test.assertRaises(http_client.Refused) as caught:
        http_client.request(http_client.Settings(base=data['base']),data['method'],data['target'],data['headers'],'')
    test.assertEqual(caught.exception.payload['target'],expect)

table_tests(Client, 'http/client_privacy.json', privacy)

class SocketFailures(unittest.TestCase):
    def test_creation_errors_are_network_failures(self):
        from unittest.mock import patch
        for error in (PermissionError(1, 'denied'), OSError(24, 'too many files')):
            with patch.object(http_client.socket, 'getaddrinfo', return_value=[(socket.AF_INET,socket.SOCK_STREAM,0,'',('127.0.0.1',1))]), patch.object(http_client.socket, 'socket', side_effect=error):
                with self.assertRaises(http_client.Refused) as caught:
                    http_client._connect(http_client.parse_url('http://127.0.0.1:1'),http_client.Settings(),http_client._Deadline(1000000000))
                self.assertEqual(caught.exception.code,'network.unreachable')
