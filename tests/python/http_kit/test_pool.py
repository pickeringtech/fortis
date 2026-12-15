"""Platform 4.6.1 (X-1420): the HTTP client's connections, against tests/cases/http/pool.json and the scripted server's
keep-alive listeners (scripted_server.py). fortis-runtime's tests/pool.rs runs the same rows on the VM's and native
code's pool.

A row's `requests` go one after another, each its `method` and `target` (`{keep}`, `{keepTls}` and `{keepLocalhost}`
are the keep-alive listeners), after `waitMs` when it gives one, from one client with the row's `client` settings
(`idleTimeoutMs`, `maxConnections`, `trust` for the test authority). It expects each request's status or failure
(`results`) and the connections the listeners accepted: `connections` where connections are kept, and on the
interpreter, which closes each one after its response, `interpreterConnections`, with `interpreterResults` where a
dropped connection that the pool cannot retry gives another result. A row counts connections on a server of its own,
so no row reuses another's."""
import time
import unittest

from support import table_tests
from interpreter import http_client, metrics
from http_kit import scripted_server


def fill(text: str, ports: dict) -> str:
    return (text.replace("{keepTls}", f"https://127.0.0.1:{ports['keepTls']}")
            .replace("{keepLocalhost}", f"http://localhost:{ports['keep']}")
            .replace("{keep}", f"http://127.0.0.1:{ports['keep']}"))


def run_row(data):
    """The results and the connections the listeners took, on a server of the row's own."""
    server = scripted_server.Scripted()
    try:
        c = data.get("client", {})
        settings = http_client.Settings(
            trust=(scripted_server.material()["authority"],) if c.get("trust") else (),
            idle_timeout_ns=c.get("idleTimeoutMs", http_client.DEFAULT_IDLE_TIMEOUT_NS // 1_000_000) * 1_000_000,
            max_connections=c.get("maxConnections", http_client.DEFAULT_MAX_CONNECTIONS))
        results = []
        for r in data["requests"]:
            if "waitMs" in r:
                time.sleep(r["waitMs"] / 1000)
            body = "{}" if r["method"] in ("POST", "PUT") else ""
            try:
                status, _, _ = http_client.request(settings, r["method"], fill(r["target"], server.ports), [], body)
                results.append(status)
            except http_client.Refused as refused:
                results.append(refused.code)
        return results, server.seen_by_keep()
    finally:
        server.stop()


class Pool(unittest.TestCase):
    def test_x1420_the_interpreter_writes_no_connection_header_and_closes(self):
        server = scripted_server.Scripted()
        try:
            target = f"http://127.0.0.1:{server.ports['keep']}/keep-echo"
            _, _, kept = http_client.request(http_client.Settings(), "GET", target, [], "")
            _, _, closed = http_client.request(http_client.Settings(idle_timeout_ns=0), "GET", target, [], "")
            self.assertNotIn("Connection", kept)
            self.assertIn("Connection: close", closed)
            self.assertEqual(server.seen_by_keep(), 2)
        finally:
            server.stop()

    def test_x1420_the_interpreters_figures(self):
        """Every call opens a connection and closes it: active 1 during the call, idle always 0."""
        server = scripted_server.Scripted()
        before = metrics.REGISTRY.opened.get("127.0.0.1", 0)
        try:
            for _ in range(3):
                http_client.request(http_client.Settings(), "GET", f"http://127.0.0.1:{server.ports['keep']}/keep", [], "")
        finally:
            server.stop()
        self.assertEqual(metrics.REGISTRY.opened["127.0.0.1"] - before, 3)
        self.assertEqual(metrics.REGISTRY.connections["127.0.0.1"], [0, 0])


def check(test, data, expect):
    results, connections = run_row(data)
    test.assertEqual(results, expect.get("interpreterResults", expect["results"]))
    test.assertEqual(connections, expect["interpreterConnections"])


table_tests(Pool, "http/pool.json", check)


if __name__ == "__main__":
    unittest.main()
