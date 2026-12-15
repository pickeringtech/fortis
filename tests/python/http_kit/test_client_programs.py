"""Platform 4.6, 8.3 (v0.3 R6; X-940): a program's client, end to end. Each row of
tests/cases/http/client_programs.json names a program whose constants `plain` and `secure` the harness points at the
scripted server's plain and HTTPS listeners (scripted_server.py) and whose `authority` it sets to the test
authority's PEM text (`plainByName` and `secureByName`, where it has them, at the same listeners by the host `localhost`);
it runs with the proxy variables naming the scripted server's second listener, which no client reads (X-1359); the program
prints what its calls give, and the row's `printed` lines are exactly what every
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
    for old, name in (('"http://by-name.invalid"', "http"), ('"https://by-name.invalid"', "https")):
        src = src.replace(old, f'"{name}://localhost:{ports[name]}"')
    return src


def proxied(ports: dict) -> dict:
    """This environment, with the variables other HTTP clients read a proxy from set to the `other` listener."""
    env = {k: v for k, v in os.environ.items() if k.lower() != "no_proxy"}
    for name in ("http_proxy", "https_proxy", "all_proxy"):
        env[name] = env[name.upper()] = f"http://127.0.0.1:{ports['other']}"
    return env


def run(command, case_input, ports) -> list:
    """The lines the program prints, run by `command` (a list, the program's path appended)."""
    with tempfile.TemporaryDirectory() as tmp:
        prog = os.path.join(tmp, os.path.basename(case_input["program"]))
        with open(prog, "w", encoding="utf-8", newline="") as f:
            f.write(prepared(case_input["program"], ports))
        p = subprocess.run(command + [prog], cwd=str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8",
                           env=proxied(ports))
    if p.returncode != 0:
        raise AssertionError(f"the program failed ({p.returncode}): {p.stdout}{p.stderr}")
    return p.stdout.splitlines()


class Programs(unittest.TestCase):
    pass


def interpreted(case_input) -> list:
    """What the interpreter prints, against a server of its own: a program may print what its `other` listener counted."""
    server = scripted_server.Scripted()
    try:
        return run(INTERPRETER, case_input, server.ports)
    finally:
        server.stop()


def _row(self, case_input, expect):
    self.assertEqual(interpreted(case_input), expect["printed"])


table_tests(Programs, "http/client_programs.json", _row)


class Constructed(unittest.TestCase):
    def test_d2330_a_client_a_program_constructs_never_exists(self):
        """`Client()`, a client made from no `Network`, is E-NAM-004 (LR 9.2; D-2330): the interpreter runs nothing."""
        fixture = os.path.join(str(ROOT), "tests", "fixtures", "http", "kit_handle_constructed.ft")
        p = subprocess.run(INTERPRETER + [fixture], cwd=str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8")
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("E-NAM-004", p.stdout + p.stderr)
        self.assertNotIn("before", p.stdout)


    def test_d2331_no_request_supplies_a_capability(self):
        """An endpoint that takes a capability (D-2332) is refused before anything runs (E-HTTP-002), so no request's
        text is ever read as one (D-2331)."""
        fixture = os.path.join(str(ROOT), "conformance", "programs", "d2332_endpoint_capability_bad.ft")
        p = subprocess.run([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "test", fixture],
                           cwd=str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8")
        records = [json.loads(l) for l in (p.stdout + p.stderr).splitlines() if l.startswith("{")]
        self.assertNotEqual(p.returncode, 0, p.stdout + p.stderr)
        self.assertIn("E-HTTP-002", {r.get("code") for r in records}, p.stdout + p.stderr)
        self.assertFalse([r for r in records if r.get("kind") == "test-result"], p.stdout + p.stderr)

    def test_d2345_a_files_own_response_is_tested_as_any_class(self):
        """A file whose class has a kit's name runs its tests: the checker's implied `or fail` positions are the file's."""
        fixture = os.path.join(str(ROOT), "tests", "fixtures", "http", "own_response.ft")
        p = subprocess.run([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "test", fixture],
                           cwd=str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8")
        records = [json.loads(l) for l in (p.stdout + p.stderr).splitlines() if l.startswith("{")]
        self.assertEqual([r["status"] for r in records if r.get("kind") == "test-result"], ["pass"], p.stdout + p.stderr)

    def test_d2346_no_request_supplies_an_authority_of_the_programs_own(self):
        """An endpoint whose parameter is an authority class that the program declares answers 422 to whatever is sent."""
        fixture = os.path.join(str(ROOT), "tests", "fixtures", "http", "authority_parameters.ft")
        p = subprocess.run([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "test", fixture],
                           cwd=str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8")
        records = [json.loads(l) for l in (p.stdout + p.stderr).splitlines() if l.startswith("{")]
        results = [(r["status"], r["test"]) for r in records if r.get("kind") == "test-result"]
        self.assertEqual(results, [("pass", "no request supplies an authority")], p.stdout + p.stderr)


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

    def test_v11_upload_forms_agree_over_loopback(self):
        self.passes("v11_upload_forms.ft", 3)

    def test_v11_downloads_agree_over_loopback(self):
        self.passes("v11_download.ft", 2)

    def test_r13_a_tests_started_server_answers_every_client(self):
        self.passes("http_start_tests.ft", 3)

    def test_d1061_a_tests_narrowed_network_and_a_started_servers_client(self):
        self.passes("http_allowed_hosts_served.ft", 6)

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
        print(json.dumps(interpreted(row["input"]), indent=1, ensure_ascii=False))
    else:
        unittest.main()
