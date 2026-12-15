"""`fortis metrics` with no switch (bin/fortis, telemetry/scrape.py; PROG-PRD-67; X-1412): a package that serves
nothing to watch is refused with E-TEL-013 before any connection; a wrong invocation is exit status 2; `--once --url`
reads a loopback service of the test's own and writes one snapshot record, exit status 0, or 1 when nothing answers.
Nothing here depends on how fast the machine is: one read, and counts only."""
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest

from support import ROOT
import diagnostics

FORTIS = str(ROOT / "bin" / "fortis")
SCHEMA = json.loads((ROOT / "reference" / "schemas" / "telemetry.schema.json").read_text(encoding="utf-8"))
EXPOSITION = ("# HELP http_requests_total Requests answered, by method, route template and status.\n"
              "# TYPE http_requests_total counter\n"
              'http_requests_total{method="GET",route="/notes/{id}",status="200"} 6\n'
              'http_requests_total{method="GET",route="/notes/{id}",status="500"} 2\n'
              "# TYPE service_ready gauge\nservice_ready 1\n")


def fortis(*args, cwd):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("APP__", "FORTIS_DEV_ROOT", "NO_COLOR"))}
    return subprocess.run([sys.executable, "-I", FORTIS, "metrics", *args], capture_output=True, text=True, encoding="utf-8",
                          cwd=cwd, env=env, timeout=300)


def package(root, source, name="tiny"):
    os.makedirs(os.path.join(root, "src"))
    with open(os.path.join(root, "project.yaml"), "w", encoding="utf-8", newline="") as f:
        f.write(f"name: {name}\nversion: 0.1.0\n")
    with open(os.path.join(root, "src", "main.ft"), "w", encoding="utf-8", newline="") as f:
        f.write(source)


class Metrics(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = EXPOSITION.encode() if self.path == "/metrics" else b"no"
        self.send_response(200 if self.path == "/metrics" else 404)
        self.send_header("Content-Type", "text/plain; version=0.0.4")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class Refusals(unittest.TestCase):
    def test_a_program_that_runs_and_ends_has_nothing_to_watch(self):
        with tempfile.TemporaryDirectory() as root:
            package(root, 'import fortis.host { Console }\n\nfunc main(console: Console) {\n  console.print("hi")\n}\n')
            out = fortis("--once", cwd=root)
        self.assertEqual(out.returncode, 1, out.stderr)
        (record,) = [json.loads(line) for line in out.stdout.splitlines()]
        self.assertEqual((record["code"], record["rule"], record["line"], record["column"]), ("E-TEL-013", "PLAT-06-15", 3, 1))
        self.assertTrue(record["file"].replace(os.sep, "/").endswith("src/main.ft"), record["file"])
        self.assertEqual((record["class"], record["severity"], record["fields"]["plan_line"]), ("Telemetry", "error", 3))
        self.assertEqual(diagnostics.schema_errors(record, json.loads((ROOT / "reference" / "schemas" / "diagnostic.schema.json").read_text(encoding="utf-8"))), [])

    def test_a_package_that_does_not_check_gets_its_records(self):
        with tempfile.TemporaryDirectory() as root:
            package(root, 'func main() {\n  let x: Int = "text"\n}\n')
            out = fortis(cwd=root)
        self.assertEqual(out.returncode, 1)
        self.assertTrue(all(json.loads(line).get("code") for line in out.stdout.splitlines()), out.stdout)
        self.assertIn("does not check; nothing watched", out.stderr)


class NoOperations(unittest.TestCase):
    def test_a_head_without_operations_serves_nothing_to_watch(self):
        """The starter with `operations` taken out of its routes: refused at its head, before any connection."""
        starter = ROOT / "reference" / "templates" / "web" / "src"
        source = (starter / "main.ft").read_text(encoding="utf-8")
        source = source.replace("{ PublicApi, get, operations, post }", "{ PublicApi, get, post }").replace(
            "routes: [Notes.add, Notes.find, operations]", "routes: [Notes.add, Notes.find]")
        head = next(n for n, text in enumerate(source.splitlines(), 1) if "application NotesService" in text)
        with tempfile.TemporaryDirectory() as root:
            package(root, source, name="starter")
            # the starter keeps its errors in src/errors.ft (the package's convention), which main.ft imports
            with open(os.path.join(root, "src", "errors.ft"), "w", encoding="utf-8", newline="") as f:
                f.write((starter / "errors.ft").read_text(encoding="utf-8"))
            out = fortis("--once", "--url", "http://127.0.0.1:9", cwd=root)
            refused = fortis("--once", cwd=root)
        self.assertEqual(refused.returncode, 1, refused.stderr)
        (record,) = [json.loads(line) for line in refused.stdout.splitlines()]
        self.assertEqual((record["code"], record["line"], record["column"], record["fields"]["field"], record["fields"]["application"]),
                         ("E-TEL-013", head, 1, "operations", "NotesService"))
        # with --url the service is read without the folder's definition: nothing answers at that port
        (snap,) = [json.loads(line) for line in out.stdout.splitlines()]
        self.assertEqual((out.returncode, snap["up"], snap["drift"]["checked"]), (1, False, False))
        self.assertIn("this folder's package serves no /metrics: drift is not checked", snap["notes"])


class Invocation(unittest.TestCase):
    def test_an_invocation_it_cannot_read(self):
        with tempfile.TemporaryDirectory() as root:
            for args in (("--window", "x"), ("--interval", "0", "--once"), ("a", "b"), ("--url", "ftp://h/metrics")):
                with self.subTest(args=args):
                    out = fortis(*args, cwd=root)
                    self.assertEqual(out.returncode, 2)
                    self.assertIn("usage: fortis metrics [DIR] [--once]", out.stderr)

    def test_outside_a_package_it_needs_an_address(self):
        with tempfile.TemporaryDirectory() as root:
            out = fortis("--once", cwd=root)
        self.assertEqual(out.returncode, 2)
        self.assertIn("no package holds this folder: name one, or give the service's address with --url", out.stderr)


class Once(unittest.TestCase):
    def test_one_snapshot_of_a_service_it_reads(self):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Metrics)
        threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory() as root:
                port = server.server_address[1]
                out = fortis("--once", "--url", f"http://127.0.0.1:{port}", cwd=root)
                text = fortis("--once", "--url", f"http://127.0.0.1:{port}/metrics", "--format", "text", cwd=root)
                windowed = fortis("--once", "--window", "1", "--url", f"http://127.0.0.1:{port}", cwd=root)
        finally:
            server.shutdown()
            server.server_close()
        self.assertEqual(out.returncode, 0, out.stderr)
        (snap,) = [json.loads(line) for line in out.stdout.splitlines()]
        self.assertEqual(diagnostics.schema_errors(snap, SCHEMA), [])
        self.assertEqual((snap["up"], snap["ready"], snap["url"], snap["port_from"]), (True, True, f"http://127.0.0.1:{port}/metrics", "--url"))
        self.assertEqual(snap["routes"], [{"method": "GET", "route": "/notes/{id}", "since_start": {
            "requests": 8, "server_errors": 2, "server_error_share": "0.25"}}])
        self.assertEqual(snap["drift"], {"checked": False, "unlisted": [], "missing": []})
        self.assertEqual(windowed.returncode, 0, windowed.stderr)
        (last,) = [json.loads(line) for line in windowed.stdout.splitlines()]      # one snapshot, from two readings
        self.assertEqual((last["window"]["scrapes"], last["routes"][0]["now"]["requests"]), (2, 0))
        self.assertEqual(text.returncode, 0, text.stderr)
        self.assertTrue(text.stdout.startswith(f"http://127.0.0.1:{port}: up, ready"), text.stdout)

    def test_nothing_answers(self):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Metrics)
        port = server.server_address[1]
        server.server_close()                       # a port nothing listens on, now
        with tempfile.TemporaryDirectory() as root:
            out = fortis("--once", "--url", f"127.0.0.1:{port}", cwd=root)
        self.assertEqual(out.returncode, 1)
        (snap,) = [json.loads(line) for line in out.stdout.splitlines()]
        self.assertEqual(diagnostics.schema_errors(snap, SCHEMA), [])
        self.assertFalse(snap["up"])
        self.assertTrue(snap["reason"].startswith(f"nothing answers at http://127.0.0.1:{port}/metrics ("), snap["reason"])


if __name__ == "__main__":
    unittest.main()
