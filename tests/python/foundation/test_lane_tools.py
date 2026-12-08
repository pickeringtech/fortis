"""The native lane's checks run their cases at once and still print and report them in their own order: pilot_tests.py
(its runs at once, the full tier's two whole-package runs at once), lock_check.py (its two companions beside its own
checks), fmt_check.py, packages_check.py and showcase_check.py (their cases at once, rows in order), tests_check.py
(its sections at once, the record sections first, every check in its written order)."""
import contextlib
import io
import subprocess
import time
import unittest
from pathlib import Path
from unittest.mock import patch

import fmt_check
import lock_check
import packages_check
import pilot_tests
import showcase_check
import tests_check
from conformance.tools import property_check


def done(code, out="", err=""):
    return subprocess.CompletedProcess([], code, out, err)


class Pilot(unittest.TestCase):
    def test_full_writes_both_outputs_in_order_and_ends_as_the_shell_would(self):
        def run(cmd):
            time.sleep(0.05 if cmd[0] == "first" else 0)       # the second finishes first
            return done(0, (cmd[0] + " out\n").encode(), (cmd[0] + " err\n").encode())
        written = []
        code = pilot_tests.full([["first"], ["second"]], run=run, write=written.append)
        self.assertEqual(code, 0)
        self.assertEqual(written, [(b"first out\n", b"first err\n"), (b"second out\n", b"second err\n")])

    def test_full_stops_at_a_failing_first_command(self):
        written = []
        code = pilot_tests.full([["first"], ["second"]], run=lambda cmd: done(3 if cmd[0] == "first" else 0, cmd[0].encode(), b""),
                                write=written.append)
        self.assertEqual((code, written), (3, [(b"first", b"")]))
        code = pilot_tests.full([["first"], ["second"]], run=lambda cmd: done(0 if cmd[0] == "first" else 5, cmd[0].encode(), b""),
                                write=written.append)
        self.assertEqual(code, 5)

    def test_full_runs_the_full_tiers_commands(self):
        self.assertEqual(pilot_tests.FULL, (["bin/fortis", "test", "examples/apps/ledger", "--format", "json"],
                                            ["compiler/target/release/fortisc", "test", "--format", "json", "examples/apps/ledger"]))
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(pilot_tests.main(["--full", "--shard", "1/2"]), 2)

    def test_parts_are_judged_as_one_run_of_every_module(self):
        one = '{"kind": "test-result", "test": "t%d", "case": "", "status": "pass"}\n'
        runs = [done(0, "", one % 1 + one % 2), done(0, "", one % 3)]
        ok, lines = pilot_tests.verdict("interpreter, modules a, b", runs)
        self.assertTrue(ok)
        self.assertEqual(lines, ["PASS interpreter, modules a, b: exit 0, 3 test results, 0 not passing"])
        ok, lines = pilot_tests.verdict("x", [done(0), done(2, "boom\n")])
        self.assertFalse(ok)
        self.assertEqual(lines[0], "FAIL x: exit 2, 0 test results, 0 not passing")

    def test_the_two_runs_print_in_order_whatever_the_jobs(self):
        calls = []

        def execute(cmd):
            calls.append(cmd)
            time.sleep(0.05 if pilot_tests.FORTISC not in cmd else 0)      # the VM's run ends first
            mods = cmd[cmd.index("examples/apps/ledger") + 1:-2] if pilot_tests.FORTISC not in cmd else []
            return done(0, "", "".join('{"kind": "test-result", "test": "%s", "case": "", "status": "pass"}\n' % m for m in mods))
        mods = {"a": 30, "b": 20, "c": 10, "d": 5}
        for jobs in ("1", "2", "12"):
            calls.clear()
            with self.subTest(jobs=jobs), patch.object(pilot_tests, "modules", return_value=mods), \
                    patch.object(pilot_tests, "execute", side_effect=execute), contextlib.redirect_stdout(io.StringIO()) as out:
                self.assertEqual(pilot_tests.main(["--jobs", jobs]), 0)
            self.assertEqual(out.getvalue().splitlines(), ["PASS interpreter, modules a, b, c, d: exit 0, 4 test results, 0 not passing",
                                                          "PASS VM, every module: exit 0, 0 test results, 0 not passing", "pilot tests: OK"])
            self.assertEqual(len(calls), 2)     # one run of every module on the interpreter, never parts of them
        with patch.object(pilot_tests, "modules", return_value=mods), patch.object(pilot_tests, "execute", side_effect=execute), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            self.assertEqual(pilot_tests.main(["--shard", "2/2", "--jobs", "4"]), 0)
        self.assertEqual(out.getvalue().splitlines()[-1], "pilot tests: OK (part 2/2)")


class Lock(unittest.TestCase):
    def test_companions_write_their_output_in_order_after_the_report(self):
        class Future:
            def __init__(self, r):
                self.r = r

            def result(self):
                return self.r

        class Pool:
            def shutdown(self, wait):
                pass
        written = []
        running = (Pool(), [Future(done(0, b"parity\n", b"")), Future(done(1, b"review\n", b"oops\n"))])
        with patch("chains.replay", side_effect=written.append), contextlib.redirect_stdout(io.StringIO()) as out:
            code = lock_check.finish([], [], 0, running)
        self.assertEqual(written, [(b"parity\n", b""), (b"review\n", b"oops\n")])
        self.assertEqual(code, 1)
        self.assertEqual(out.getvalue(), "lock check: FAILED\n")
        self.assertEqual([label for label, _ in lock_check.companions()], ["parity", "review"])


class Rows(unittest.TestCase):
    def test_fmt_sections_keep_their_rows_in_order(self):
        def row(name):
            def make(item):
                time.sleep(0.01 * (3 - len(str(item)) % 3))
                return {name: item}
            return make
        listing = ["c.ft", "a.ft", "b.ft", "notes.txt"]
        with patch.object(fmt_check.os, "listdir", return_value=listing), \
                patch.object(fmt_check, "migration_row", side_effect=row("migration")), \
                patch.object(fmt_check, "conversion_row", side_effect=row("conversion")), \
                patch.object(fmt_check, "claims_row", side_effect=row("claims")):
            self.assertEqual(fmt_check.migrations(4), [{"migration": f} for f in ("a.ft", "b.ft", "c.ft")])
            self.assertEqual(fmt_check.conversions(4), [{"conversion": f} for f in ("a.ft", "b.ft", "c.ft")])
            self.assertEqual(fmt_check.claims(4), [{"claims": f} for f in ("a.ft", "b.ft", "c.ft")])

    def test_packages_prints_each_fixtures_lines_in_order(self):
        names = ["b.pkg", "a.pkg", "c.pkg"]

        def judge(item):
            name, commit = item
            return {"id": "PKG-" + name, "commit": commit}, [f"     PKG-{name}: note", f"PASS PKG-{name}"], name != "c.pkg"
        dumped = []
        with patch.object(packages_check.os, "listdir", return_value=names), \
                patch.object(packages_check.os.path, "exists", return_value=True), \
                patch.object(packages_check, "judge_fixture", side_effect=judge), \
                patch.object(packages_check.json, "dump", side_effect=lambda v, *a, **k: dumped.append(v)), \
                patch("builtins.open"), patch.object(packages_check, "grammar"), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            self.assertEqual(packages_check.main(["--jobs", "1"]), 1)
        self.assertEqual([r["id"] for r in dumped[0]["results"]], ["PKG-a.pkg", "PKG-b.pkg", "PKG-c.pkg"])
        self.assertEqual(out.getvalue().splitlines()[:6], ["     PKG-a.pkg: note", "PASS PKG-a.pkg", "     PKG-b.pkg: note",
                                                           "PASS PKG-b.pkg", "     PKG-c.pkg: note", "PASS PKG-c.pkg"])

    def test_showcase_judges_a_program_with_docset_and_a_package_by_its_kind(self):
        with patch.object(showcase_check.docset, "judge", return_value="program") as judge, \
                patch.object(showcase_check, "judge_orders", return_value="orders"), \
                patch.object(showcase_check, "judge_package", return_value="package"):
            self.assertEqual(showcase_check.judge_case(("program", {"id": "x"})), "program")
            self.assertEqual(judge.call_args.args[0], {"id": "x"})
            self.assertEqual(showcase_check.judge_case(("package", Path("examples/showcase/v0.6.0-orders"))), "orders")
            self.assertEqual(showcase_check.judge_case(("package", Path("examples/showcase/v0.4.0-shop"))), "package")



class TestsCheck(unittest.TestCase):
    def test_property_parts_keep_checks_order(self):
        calls = []
        with patch.object(property_check, "budget_rows", return_value=["b1", "b2"]), \
                patch.object(property_check, "runner_rows", return_value=["r1"]), \
                patch.object(property_check, "budget_row", side_effect=lambda e, row: calls.append(row)), \
                patch.object(property_check, "runner_row", side_effect=lambda e, row: calls.append(row)), \
                patch.object(property_check, "private_constructor", side_effect=lambda e: calls.append("private")), \
                patch.object(property_check, "fuzz_shrinking", side_effect=lambda e, b: calls.append("fuzz " + b)):
            property_check.check(lambda *a: None)
        self.assertEqual(calls, ["b1", "b2", "r1", "private", "fuzz interpreter", "fuzz vm", "fuzz native"])

    def test_sections_report_in_their_written_order_with_the_record_sections_first(self):
        order, started = [], []

        def section(name, delay=0.0, value=None):
            def run(expect):
                started.append(name)
                time.sleep(delay)
                expect(name, True)
                return value
            return run
        from conformance.tools import runtime_records_check, test_modules_check, snapshots_check
        names = ["modes", "application", "package_module", "alias_of_string", "two_dots", "test_records", "defect_cases"]
        patches = [patch.object(tests_check, n, side_effect=section(n, 0.02 * (len(names) - i), ["modes records"] if n == "modes" else None))
                   for i, n in enumerate(names)]
        patches += [patch.object(runtime_records_check, "check", side_effect=lambda e, case: (started.append("records " + case), e("records " + case, True))),
                    patch.object(test_modules_check, "check", side_effect=section("modules")),
                    patch.object(property_check, "parts", return_value=[section("property")]),
                    patch.object(snapshots_check, "check", side_effect=lambda e, *runners: e("snapshots", True))]
        with contextlib.ExitStack() as stack:
            for p in patches:
                stack.enter_context(p)
            stack.enter_context(patch.object(tests_check.json, "dump", side_effect=lambda v, *a, **k: order.append(v["records"])))
            stack.enter_context(patch("builtins.open"))
            out = stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
            self.assertEqual(tests_check.main(["--json", "--jobs", "8"]), 0)
        records = ["records " + case for case, _ in runtime_records_check.ROWS]
        self.assertEqual(out.getvalue().splitlines()[:-3], ["PASS " + n for n in records + ["modules"] + names + ["property", "snapshots"]])
        self.assertEqual(set(started[:len(records)]), set(records))     # the record sections run first, alone
        self.assertEqual(order, [["modes records"]])


if __name__ == "__main__":
    unittest.main()
