"""Platform 4.6, 8.3 (v0.3 R6; X-940): a program's client, end to end. Each row of
tests/cases/http/client_programs.json names a program whose constants `plain` and `secure` the harness points at the
scripted server's plain and HTTPS listeners (scripted_server.py) and whose `authority` it sets to the test
authority's PEM text; the program prints what its calls give, and the row's `printed` lines are exactly what every
backend prints. This runs the interpreter (`fortis run`); compiler/crates/fortisc/tests/http_backends.rs runs the
VM and native code against the same rows.

Run as a script with `--observe NAME`, it prints what the interpreter prints for that row."""
import json
import os
import subprocess
import sys
import tempfile
import unittest

from support import ROOT, read_cases, table_tests
from http_kit import scripted_server

INTERPRETER = [sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "run"]


def fortis_text(text: str) -> str:
    """A Fortis string literal holding `text`."""
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("$", "\\$") + '"'


def prepared(program: str, ports: dict) -> str:
    """The program's source with the scripted server's URLs and authority in place of its constants."""
    with open(os.path.join(str(ROOT), program), encoding="utf-8") as f:
        src = f.read()
    for old, new in (('"http://scripted.invalid"', f'"http://127.0.0.1:{ports["http"]}"'),
                     ('"https://scripted.invalid"', f'"https://127.0.0.1:{ports["https"]}"'),
                     ('"no authority"', fortis_text(scripted_server.material()["authority"]))):
        if old not in src:
            raise AssertionError(f"{old} is not in {program}")
        src = src.replace(old, new)
    return src


def run(command, case_input, ports) -> list:
    """The lines the program prints, run by `command` (a list, the program's path appended)."""
    with tempfile.TemporaryDirectory() as tmp:
        prog = os.path.join(tmp, os.path.basename(case_input["program"]))
        with open(prog, "w", encoding="utf-8", newline="") as f:
            f.write(prepared(case_input["program"], ports))
        p = subprocess.run(command + [prog], cwd=str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8")
    if p.returncode != 0:
        raise AssertionError(f"the program failed ({p.returncode}): {p.stdout}{p.stderr}")
    return p.stdout.splitlines()


SERVER = None


def ports() -> dict:
    global SERVER
    if SERVER is None:
        SERVER = scripted_server.Scripted()
    return SERVER.ports


class Programs(unittest.TestCase):
    pass


def _row(self, case_input, expect):
    self.assertEqual(run(INTERPRETER, case_input, ports()), expect["printed"])


table_tests(Programs, "http/client_programs.json", _row)


class Started(unittest.TestCase):
    """R13 (X-941): conformance/programs/http_start_tests.ft's tests start the application on a test's loopback
    `Network` and ask it with both kinds of client; compiler/crates/fortisc/tests/http_client_backends.rs runs them
    on the VM and natively."""

    def passes(self, name: str, count: int, scratch=False):
        fixture = os.path.join(str(ROOT), "conformance", "programs", name)
        with tempfile.TemporaryDirectory() as tmp:
            p = subprocess.run([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "test", fixture],
                               cwd=tmp if scratch else str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8")
        records = [json.loads(l) for l in (p.stdout + p.stderr).splitlines() if l.startswith("{")]
        results = {r["test"]: r["status"] for r in records if r.get("kind") == "test-result"}
        self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertEqual((len(results), set(results.values())), (count, {"pass"}), results)

    def test_v04_session_pages(self):
        self.passes("v04_session_pages.ft", 1, scratch=True)

    def test_v04_reading_list(self):
        self.passes("v04_reading_list.ft", 1, scratch=True)

    def test_v04_pages_and_forms_agree_over_loopback(self):
        self.passes("http_pages_forms.ft", 2)

    def test_r13_a_tests_started_server_answers_every_client(self):
        self.passes("http_start_tests.ft", 3)

    def test_x942_a_server_started_with_tls_answers_a_client_that_trusts_it(self):
        self.passes("http_tls_served.ft", 3)

    def test_d1058_a_tests_own_secret_authenticates_its_request(self):
        self.passes("http_test_secret.ft", 1)

    def test_d1060_each_tests_server_counts_only_that_tests_requests_and_records(self):
        self.passes("http_metrics_per_test.ft", 2)

    def test_d1125_a_started_servers_state_is_cleaned_up_when_it_is_destroyed(self):
        self.passes("http_cleanup_served.ft", 1)

    def test_d1126_a_request_that_times_out_mid_handler_fails_its_test_and_the_run_goes_on(self):
        fixture = os.path.join(str(ROOT), "conformance", "programs", "http_test_timeout_mid_handler.ft")
        p = subprocess.run([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "test", fixture],
                           cwd=str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8")
        records = [json.loads(l) for l in (p.stdout + p.stderr).splitlines() if l.startswith("{")]
        results = {r["test"]: (r["status"], r["evidence"].get("actual")) for r in records if r.get("kind") == "test-result"}
        self.assertEqual(p.returncode, 1, p.stdout + p.stderr)
        self.assertEqual(results, {
            "a request that times out while its handler runs fails the test": ("fail", "failure http.timeout"),
            "after such a request the test and the server go on": ("pass", None)}, p.stdout + p.stderr)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--observe":
        row = next(r for r in read_cases("http/client_programs.json") if r["name"] == sys.argv[2])
        print(json.dumps(run(INTERPRETER, row["input"], ports()), indent=1, ensure_ascii=False))
    else:
        unittest.main()
