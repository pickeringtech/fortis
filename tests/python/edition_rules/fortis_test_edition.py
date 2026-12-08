"""The reference toolchain with the test-only edition registered (LR 4.8; X-1245, X-1328), for the tests that run it as
a process: `python3 -I tests/python/edition_rules/fortis_test_edition.py ARGS` runs `bin/fortis ARGS` as a test needs
it. The shipped toolchain has no switch for the test-only edition; only a test runs this file. A run that `fortis
migrate` makes of the reference toolchain goes through this file too, so it knows the same editions."""
import os
import runpy
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
sys.path.insert(0, os.path.join(ROOT, "conformance", "tools"))
import editions  # noqa: E402
import migrate  # noqa: E402

editions._TEST[0] = True
migrate.REFERENCE = [sys.executable, "-I", os.path.abspath(__file__)]
FORTIS = os.path.join(ROOT, "bin", "fortis")
sys.argv = [FORTIS] + sys.argv[1:]
runpy.run_path(FORTIS, run_name="__main__")
