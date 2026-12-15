"""D-1061, X-1359: which hosts a `Network` narrowed by `allowHosts` reaches, interpreter/egress.py against the shared
table tests/cases/http/allowed_hosts.json, which fortis-runtime's tests/allowed_hosts.rs reads too.

A row's `lists` narrow a `Network` one after another, and `host` is what a connection would be made to. The expectation
is whether the host is reached, or `bad`, the index of the entry its last list is refused for."""
import unittest
from unittest.mock import patch

from support import table_tests
from interpreter import egress, http_client


def observed(lists, host):
    hosts = None
    for texts in lists:
        try:
            hosts = egress.narrow(hosts, texts)
        except egress.BadHost as bad:
            return {"bad": bad.index}
    return egress.permits(hosts, host)


def check(test, data, expect):
    test.assertEqual(observed(data["lists"], data["host"]), expect, data)


class AllowedHosts(unittest.TestCase):
    def test_a_network_never_narrowed_reaches_every_host(self):
        for host in ("api.example.com", "127.0.0.1", "2130706433", "::1"):
            self.assertTrue(egress.permits(None, host), host)

    def test_a_refusal_shows_a_host_and_nothing_else(self):
        self.assertEqual(egress.shown("API.example.com"), "API.example.com")
        for text in ("user:secret@api.example.com", "https://api.example.com/?key=secret", ""):
            self.assertEqual(egress.shown(text), "")


table_tests(AllowedHosts, "http/allowed_hosts.json", check)


class BeforeAnyLookup(unittest.TestCase):
    """A refused host is neither looked up nor connected to."""

    def refused(self, settings, target):
        def never(*_, **__):
            raise AssertionError("a lookup or a connection")
        with patch.object(http_client.socket, "getaddrinfo", never), patch.object(http_client.socket, "socket", never):
            with self.assertRaises(http_client.Refused) as caught:
                http_client.request(settings, "POST", target, [("Authorization", "Bearer secret")], "secret")
        return caught.exception.code, caught.exception.payload

    def test_a_host_outside_the_list(self):
        settings = http_client.Settings(hosts=egress.narrow(None, ["api.example.com"]))
        for target, host in (("https://Evil.example/path?key=secret", "evil.example"), ("http://127.0.0.1:81/", "127.0.0.1:81"),
                             ("http://[2001:DB8::1]/", "[2001:db8::1]"), ("http://2130706433/", "2130706433")):
            self.assertEqual(self.refused(settings, target), ("network.not_allowed", {"host": host}), target)

    def test_the_list_comes_before_a_tests_loopback(self):
        settings = http_client.Settings(loopback=True, hosts=egress.narrow(None, ["api.example.com"]))
        self.assertEqual(self.refused(settings, "http://localhost/")[0], "network.not_allowed")
        self.assertEqual(self.refused(settings, "http://api.example.com/")[0], "network.unreachable")

    def test_a_running_servers_client_keeps_the_list(self):
        settings = http_client.Settings(base="http://127.0.0.1:9", loopback=True, hosts=egress.narrow(None, []))
        self.assertEqual(self.refused(settings, "/path"), ("network.not_allowed", {"host": "127.0.0.1:9"}))


class TlsNames(unittest.TestCase):
    def test_a_name_is_checked_without_its_final_dot(self):
        """D-3134: the name every TLS client sends and checks drops the dot that may end a name, as rustls does."""
        for host, name in (("mail.example.com.", "mail.example.com"), ("mail.example.com", "mail.example.com"),
                           ("localhost.", "localhost"), ("127.0.0.1", "127.0.0.1"), ("::1", "::1")):
            self.assertEqual(egress.tls_name(host), name, host)


if __name__ == "__main__":
    unittest.main()
