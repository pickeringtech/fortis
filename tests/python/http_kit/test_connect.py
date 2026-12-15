"""Platform 2.2, 4.6 (D-1062, X-1420): looking a host up and connecting to it, interpreter/connect.py and the address
rules of interpreter/egress.py, through their seams (a resolver table and a scripted connector on a clock of its own).
fortis-runtime's tests/connect.rs reads the same two tables.

tests/cases/http/resolved_hosts.json: a row's `scope` is an address and the expectation its scope; otherwise its `lists`
narrow a `Network` one after another (none: never narrowed), `loopback` makes it a test's, and each of its `answers` (a
host and the addresses the resolver gave for it, in order, against one record of first answers) expects the addresses
kept or the failure.

tests/cases/http/connect.json: `lookup` is a host, with the resolver's `answer` (a list, or `fails`; none when the
resolver must not be asked), expecting the `addresses` or the `failure`; `interleave` is the system's order of
addresses, expecting the order of the attempts; `race` gives each address's attempt (`connected`, `refused` after
`afterMs`, or `silent`, never answering) and the `deadlineMs`, expecting the attempts `started` (each its address and
its start in milliseconds) and the address `connected` or the `failure`; `resolve` is `network.resolve(host)` with the
`lists`, `loopback` and `answer` as above, and `timeoutMs` its deadline (10 seconds when none), expecting the `address`
or the `failure` and its `host`."""
import threading
import time
import unittest

from support import table_tests
from interpreter import connect, egress


def narrowed(lists):
    hosts = None
    for texts in lists:
        hosts = egress.narrow(hosts, texts)
    return hosts


def table_resolver(answer, asked):
    """The seam's resolver: `answer`'s addresses, failing for `fails`; with no answer, it must not be asked."""
    def resolver(host, port):
        asked.append(host)
        if answer is None:
            raise AssertionError(f"{host} was looked up")
        if answer == "fails":
            raise OSError("no such host")
        return [connect.sockaddr(a, port) for a in answer]
    return resolver


def check_rules(test, data, expect):
    if "scope" in data:
        test.assertEqual(egress.scope(data["scope"]), expect)
        return
    hosts = narrowed(data["lists"]) if "lists" in data else None
    record = egress.Scopes()
    got = []
    for answer in data["answers"]:
        addresses = [connect.sockaddr(a, 443) for a in answer["addresses"]]
        try:
            kept = connect.permitted(addresses, answer["host"], hosts, data.get("loopback", False), record)
            got.append([connect.text_of(a) for a in kept])
        except connect.NotAllowed:
            got.append({"failure": "network.not_allowed"})
        except connect.Unreachable:
            got.append({"failure": "network.unreachable"})
    test.assertEqual(got, expect)


class ResolvedHosts(unittest.TestCase):
    pass


table_tests(ResolvedHosts, "http/resolved_hosts.json", check_rules)


class Scripted:
    """The seam's connector: each address's attempt finishes `afterMs` after it starts, as planned, on a clock that
    moves only when the race waits."""

    def __init__(self, attempts):
        self.plan = {a["address"]: (a["afterMs"] * 1_000_000, a["result"]) for a in attempts}
        self.t = 0
        self.running = {}
        self.started = []

    def now(self):
        return self.t

    def start(self, index, addr):
        text = connect.text_of(addr)
        after, result = self.plan[text]
        self.started.append([text, self.t // 1_000_000])
        self.running[index] = (None if result == "silent" else self.t + after, result, text)
        return None

    def wait(self, timeout_ns):
        due = [at for at, _, _ in self.running.values() if at is not None]
        until = self.t + max(0, timeout_ns)
        if not due or min(due) > until:
            self.t = until
            return []
        self.t = min(due)
        out = []
        for i in sorted(self.running):
            at, result, text = self.running[i]
            if at == self.t:
                del self.running[i]
                out.append((i, text if result == "connected" else None))
        return out

    def close(self, conn):
        pass

    def finish(self):
        pass


def check_connect(test, data, expect):
    if "lookup" in data:
        asked = []
        try:
            got = {"addresses": [connect.text_of(a) for a in connect.lookup(
                data["lookup"], 443, time.monotonic() + 30, table_resolver(data.get("answer"), asked))]}
        except connect.Unreachable:
            got = {"failure": "unreachable"}
        test.assertEqual(got, expect)
        test.assertEqual(asked, [data["lookup"]] if "answer" in data else [])
    elif "interleave" in data:
        order = connect.interleaved([connect.sockaddr(a, 443) for a in data["interleave"]])
        test.assertEqual([connect.text_of(a) for a in order], expect)
    elif "race" in data:
        scripted = Scripted(data["race"])
        addresses = [connect.sockaddr(a["address"], 443) for a in data["race"]]
        try:
            got = {"connected": connect.race(addresses, data["deadlineMs"] * 1_000_000, scripted)}
        except connect.Late:
            got = {"failure": "late"}
        except connect.Unreachable:
            got = {"failure": "unreachable"}
        test.assertEqual({"started": scripted.started, **got}, expect)
    else:
        asked = []
        hosts = narrowed(data["lists"]) if "lists" in data else None
        address, refused = connect.resolve(hosts, data.get("loopback", False), data["resolve"],
                                           data.get("timeoutMs", 10_000) * 1_000_000,
                                           table_resolver(data.get("answer"), asked), egress.Scopes())
        got = {"address": address} if refused is None else {"failure": refused[0], "host": refused[1]}
        test.assertEqual(got, expect)
        if "answer" not in data:
            test.assertEqual(asked, [])


class Connect(unittest.TestCase):
    pass


table_tests(Connect, "http/connect.json", check_connect)


class Lookups(unittest.TestCase):
    """The deadline bounds a lookup, and a process runs at most 16 at once. No test asserts that something happens
    within a time: a bound is the deadline plus two seconds, which a loaded machine still meets."""

    def held(self):
        """A resolver that answers only when released, and the event that releases it."""
        release = threading.Event()

        def resolver(host, port):
            release.wait(30)
            return [connect.sockaddr("203.0.113.10", port)]
        self.addCleanup(release.set)
        return resolver, release

    def test_a_lookup_past_its_deadline_is_late(self):
        resolver, _ = self.held()
        began = time.monotonic()
        with self.assertRaises(connect.Late):
            connect.lookup("api.example.com", 443, began + 0.3, resolver, threading.BoundedSemaphore(16))
        self.assertLess(time.monotonic() - began, 2.3)

    def test_a_lookup_past_its_deadline_before_it_starts_asks_no_one(self):
        """No helper is taken and no resolver asked (Antigravity's review of NET, 4)."""
        slots = threading.BoundedSemaphore(1)
        asked = []
        with self.assertRaises(connect.Late):
            connect.lookup("expired.example", 443, time.monotonic() - 0.001, table_resolver(None, asked), slots)
        self.assertEqual(asked, [])
        found = connect.lookup("next.example", 443, time.monotonic() + 20, table_resolver(["203.0.113.10"], asked), slots)
        self.assertEqual([connect.text_of(a) for a in found], ["203.0.113.10"])

    def test_a_client_call_past_its_deadline_is_its_timeout(self):
        resolver, _ = self.held()
        with self.assertRaises(connect.Late):
            connect.connect("api.example.com", 443, time.monotonic() + 0.3, resolver=resolver)

    def test_the_seventeenth_lookup_waits_for_a_helper(self):
        slots = threading.BoundedSemaphore(connect.MAX_LOOKUPS)
        held, release = self.held()
        entered = threading.Semaphore(0)
        late = []

        def resolver(host, port):
            entered.release()
            return held(host, port)

        def one():
            try:
                connect.lookup("api.example.com", 443, time.monotonic() + 30, resolver, slots)
            except connect.Late:
                late.append(1)
        helpers = [threading.Thread(target=one, daemon=True) for _ in range(connect.MAX_LOOKUPS)]
        for t in helpers:
            t.start()
        for _ in helpers:                                          # every helper holds its slot
            self.assertTrue(entered.acquire(timeout=20))
        asked = []
        with self.assertRaises(connect.Late):
            connect.lookup("other.example", 443, time.monotonic() + 0.3, table_resolver(None, asked), slots)
        self.assertEqual(asked, [])
        release.set()
        for t in helpers:
            t.join(20)
        self.assertEqual(late, [])
        found = connect.lookup("api.example.com", 443, time.monotonic() + 20, table_resolver(["203.0.113.10"], []), slots)
        self.assertEqual([connect.text_of(a) for a in found], ["203.0.113.10"])

    def test_a_resolvers_answer_after_the_deadline_is_dropped(self):
        resolver, release = self.held()
        slots = threading.BoundedSemaphore(1)
        with self.assertRaises(connect.Late):
            connect.lookup("api.example.com", 443, time.monotonic() + 0.2, resolver, slots)
        release.set()
        self.assertTrue(slots.acquire(timeout=20))           # the helper gives its slot back when its answer comes
        slots.release()


class Sockets(unittest.TestCase):
    """The real connector on loopback: no lookup, a listener on a port the system picks."""

    def test_a_connection_to_a_listener(self):
        import socket
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(8)
            port = listener.getsockname()[1]
            s = connect.connect("127.0.0.1", port, time.monotonic() + 20)
            try:
                self.assertEqual(s.getpeername()[1], port)
                self.assertTrue(s.getblocking())
            finally:
                s.close()

    def test_localhost_tries_its_next_address_when_one_refuses(self):
        import socket
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(8)
            port = listener.getsockname()[1]
            refused = connect.sockaddr("127.0.0.1", 1)
            s = connect.race([(refused[0], ("127.0.0.1", self.closed_port())), connect.sockaddr("127.0.0.1", port)],
                             time.monotonic_ns() + 20 * 10**9)
            try:
                self.assertEqual(s.getpeername()[1], port)
            finally:
                s.close()

    def test_every_address_refused_is_unreachable(self):
        with self.assertRaises(connect.Unreachable):
            connect.connect("127.0.0.1", self.closed_port(), time.monotonic() + 20)

    @staticmethod
    def closed_port():
        import socket
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            return s.getsockname()[1]


if __name__ == "__main__":
    unittest.main()
