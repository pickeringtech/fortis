"""X-1419: a program's mailer, end to end. Each row of tests/cases/mail/smtp_programs.json names a program whose
constants `port` and `authority` the harness points at the scripted SMTP server (scripted_smtp.py) and at the test
authority's PEM text, runs with `SMTP_PASSWORD` set, and serves the program's sessions with the row's `scripts`, one for
each connection in the order it makes them; the program prints what its sends give, and the row's `printed` lines are
exactly what every backend prints. This runs the interpreter (`fortis run`); compiler/crates/fortisc/tests/mail_backends.rs
runs the VM and native code against the same rows."""
import os
import subprocess
import sys
import tempfile
import unittest

from support import ROOT, table_tests
from mail_kit import scripted_smtp

INTERPRETER = [sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "run"]
PORT = "const port: Int<1..65535> = 2525"
AUTHORITY = '"no authority"'


def fortis_text(text: str) -> str:
    """A Fortis string literal holding `text`."""
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("$", "\\$") + '"'


def prepared(program: str, port: int) -> str:
    """The program with the server's port in place of its constant `port`, which it must have, and the test authority's
    PEM text in place of `"no authority"`, when it has that constant (a program that makes no TLS session has none)."""
    with open(os.path.join(str(ROOT), program), encoding="utf-8") as f:
        src = f.read()
    if PORT not in src:
        raise AssertionError(f"{PORT} is not in {program}")
    return src.replace(PORT, f"const port: Int<1..65535> = {port}").replace(AUTHORITY, fortis_text(scripted_smtp.authority()))


def printed(case_input) -> list:
    session = scripted_smtp.Session(scripts=case_input["scripts"])
    with tempfile.TemporaryDirectory() as tmp:
        prog = os.path.join(tmp, os.path.basename(case_input["program"]))
        with open(prog, "w", encoding="utf-8", newline="") as f:
            f.write(prepared(case_input["program"], session.port))
        p = subprocess.run(INTERPRETER + [prog], cwd=str(ROOT), capture_output=True, text=True, timeout=300, encoding="utf-8",
                           env=dict(os.environ, SMTP_PASSWORD="s3cret"))
    if p.returncode != 0:
        raise AssertionError(f"the program failed ({p.returncode}): {p.stdout}{p.stderr}")
    return p.stdout.splitlines()


class Programs(unittest.TestCase):
    pass


table_tests(Programs, "mail/smtp_programs.json", lambda test, data, expect: test.assertEqual(printed(data), expect["printed"]))
