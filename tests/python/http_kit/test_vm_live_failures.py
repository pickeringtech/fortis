"""D-1860: a service that `fortisc vm` serves writes each runtime failure that a handler reports on standard error when it
is reported, as native code and the interpreter do, before the request's access record and while the service runs; the
harness's report on standard output, written when the service stops, still lists it, and standard error has it once.
D-3087 (Antigravity): `fortisc test`, which writes a test's records itself, writes such a record once too."""
import json
import os
import shutil
import socket
import subprocess
import tempfile
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path

from support import ROOT
import hostcmd

FORTISC = Path(hostcmd.executable(ROOT / "compiler" / "target" / "release" / "fortisc"))
SERVICE = """import fortis.host { Clock, Network }
import fortis.http.server { PublicApi, get }

error Boom {
  code: "live.boom"
}

export class State {}

try func boom() Int {
  fail Boom()
}

@get("/boom")
export PublicApi func reported() Int {
  let x = boom() catch e {
    report e
    return 0
  }
  return x
}

export application Live {
  state: State
  routes: [reported]
}

try func main(network: Network, clock: Clock, args: List[String]) {
  let port = (args.first() ?? "1") as Int<1..65535> or fail
  Live.run(network, clock, port: port, state: State()) or fail
}
"""


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


@unittest.skipUnless(FORTISC.is_file() and os.name == "posix", "needs fortisc, and a POSIX host to stop the service")
class LiveFailures(unittest.TestCase):
    def setUp(self):
        self.top = Path(tempfile.mkdtemp(prefix="fortis-vm-live-"))
        self.addCleanup(shutil.rmtree, self.top, True)
        (self.top / "live.ft").write_text(SERVICE, encoding="utf-8", newline="")

    def records(self):
        text = (self.top / "err.log").read_text(encoding="utf-8")
        return [json.loads(line) for line in text.splitlines() if line.startswith("{")]

    def test_a_handlers_failure_record_is_written_while_the_service_runs(self):
        port = free_port()
        with open(self.top / "err.log", "w", encoding="utf-8", newline="") as err, open(self.top / "out.log", "w", encoding="utf-8", newline="") as out:
            service = subprocess.Popen([str(FORTISC), "vm", "live.ft", "--", str(port)], cwd=self.top, stdout=out, stderr=err)
        try:
            deadline = time.monotonic() + 120
            answered = None
            while answered is None and time.monotonic() < deadline and service.poll() is None:
                try:
                    with urllib.request.urlopen(f"http://127.0.0.1:{port}/boom", timeout=10) as r:
                        answered = (r.status, r.read())
                except (urllib.error.URLError, ConnectionError, OSError):
                    time.sleep(0.2)
            self.assertEqual(answered, (200, b"0"), (self.top / "err.log").read_text(encoding="utf-8"))
            # the access record follows the answer; the failure record was written before it
            while time.monotonic() < deadline and not any(r.get("kind") == "access" for r in self.records()):
                time.sleep(0.1)
            running = [r.get("kind") for r in self.records()]
            self.assertEqual(running, ["runtime-failure", "access"], running)
            self.assertIsNone(service.poll(), "the service still runs")
        finally:
            service.terminate()
            try:
                service.wait(timeout=60)
            except subprocess.TimeoutExpired:
                service.kill()
                service.wait(timeout=30)
        failures = [r for r in self.records() if r.get("kind") == "runtime-failure"]
        self.assertEqual([(r["code"], r["reported_by"]) for r in failures], [("live.boom", "report")])
        report = (self.top / "out.log").read_text(encoding="utf-8").splitlines()
        self.assertEqual([json.loads(l[len("failure-record: "):])["code"] for l in report if l.startswith("failure-record: ")], ["live.boom"])

    def test_a_test_writes_a_handlers_failure_record_once(self):
        test = SERVICE.split("try func main")[0] + """test "hit_boom" (network: Network) {
  let server = Live.start(network, state: State())
  let r = server.client().get("/boom")
  expect r.status == 200
}
"""
        (self.top / "live.ft").write_text(test, encoding="utf-8", newline="")
        for form in ("json", "text"):
            with self.subTest(form=form):
                run = subprocess.run([str(FORTISC), "test", "--format", form, "live.ft"], cwd=self.top, capture_output=True,
                                     text=True, encoding="utf-8", timeout=300)
                self.assertEqual(run.returncode, 0, run.stderr)
                lines = run.stderr.splitlines()
                written = [l for l in lines if '"runtime-failure"' in l or l.startswith("failure live.boom")]
                self.assertEqual(len(written), 1, run.stderr)


if __name__ == "__main__":
    unittest.main()
