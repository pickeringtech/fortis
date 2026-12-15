"""Cheap checks of the documentation harness; backend execution stays in the gate."""
import support

from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import docset_check as docset
import gate
import showcase_check as showcase


class VmOutput(unittest.TestCase):
    def result(self, code, output, metadata):
        with patch.object(docset, "run", return_value=(code, output, metadata)) as run:
            result = docset.run_backend("vm", "example.ft", False, "example")
        self.assertIn("--stdout", run.call_args.args[0])
        return result

    def test_console_text_is_preserved(self):
        output = "tea | cake\none\ntwo\n\nobserved: refused:literal\n"
        self.assertEqual(self.result(0, output, "trace: \n")[:2], (0, output))

    def test_failing_main_keeps_its_status_and_output(self):
        self.assertEqual(self.result(1, "before failure\n", "trace: enter|fail\n")[:2],
                         (1, "before failure\n"))

    def test_refusal_is_not_a_failing_main(self):
        self.assertEqual(self.result(1, "", "observed: refused:E-TYP-040\n")[0], 4)

    def test_defect_uses_the_documentation_exit_convention(self):
        self.assertEqual(self.result(3, "", "trace: defect\n")[0], 3)

    def test_the_old_defect_status_is_no_longer_a_defect(self):
        # the VM's defect status is the program's 3, as on the interpreter (D-59.2); 101 is a tool's panic
        self.assertEqual(self.result(101, "", "trace: defect\n")[0], 4)

    def test_dynamic_stop_or_tool_error_cannot_pass_as_a_program_failure(self):
        for code in (2, 7, -9):
            with self.subTest(code=code):
                self.assertEqual(self.result(code, "", "trace: stopped\n")[0], 4)


class Showcase(unittest.TestCase):
    SOURCE = '// accept\nfunc main() {}\ntest "example" { expect true }\n'
    OUTPUT = "tea | cake\n\n"

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.program = self.root / "examples/showcase/v0.1.0-coffee.ft"
        self.program.parent.mkdir(parents=True)
        self.program.write_text(self.SOURCE, encoding='utf-8', newline='')
        self.program.with_suffix(".stdout").write_text(self.OUTPUT, encoding='utf-8', newline='')
        self.page = self.root / "docs/guide/worked-example.md"
        self.page.parent.mkdir(parents=True)
        self.page.write_text(self.guide(), encoding='utf-8', newline='')
        (self.root / "build").mkdir()

    def guide(self, source=None, output=None):
        source = self.SOURCE if source is None else source
        output = self.OUTPUT if output is None else output
        return f"```fortis\n{source}```\n\n```output\n{output}```\n"

    def run_showcase(self, backend_ok=True):
        output = io.StringIO()
        with patch.object(showcase, "ROOT", self.root), patch.object(docset, "WORK", str(self.root / "build/docset")), \
                patch.object(showcase.sys, "argv", ["showcase_check.py", "--json"]), \
                patch.object(docset, "judge", return_value={"ok": backend_ok, "checks": []}) as judge, \
                patch.object(showcase, "judge_starter", side_effect=lambda template: {"id": template, "ok": True, "checks": []}), \
                patch.object(showcase.tutorial, "judge", side_effect=lambda page: {"id": page, "ok": True, "checks": []}), \
                redirect_stdout(output):
            code = showcase.main()
        report = json.loads((self.root / "build/showcase.json").read_text(encoding='utf-8'))
        return code, report, judge

    def test_matching_source_and_exact_output_reach_backend_checks(self):
        code, report, judge = self.run_showcase()
        self.assertEqual((code, report["problems"]), (0, []))
        judge.assert_called_once()
        fixture = judge.call_args.args[0]
        self.assertEqual(fixture["src"], self.SOURCE)
        self.assertEqual(fixture["expect"], ("output", "tea | cake\n"))

    def test_no_programs_is_a_failure(self):
        self.program.unlink()
        code, report, judge = self.run_showcase()
        self.assertEqual(code, 1)
        self.assertIn("no pinned showcase programs", report["problems"])
        judge.assert_not_called()

    def test_missing_stdout_does_not_run_unpinned_program(self):
        self.program.with_suffix(".stdout").unlink()
        code, report, judge = self.run_showcase()
        self.assertEqual(code, 1)
        self.assertTrue(any("missing .stdout" in p for p in report["problems"]))
        judge.assert_not_called()

    def test_changed_or_duplicated_guide_source_fails(self):
        for page in (self.guide(source=self.SOURCE + "// changed\n"), self.guide() * 2):
            with self.subTest(page=page):
                self.page.write_text(page, encoding='utf-8', newline='')
                code, report, _ = self.run_showcase()
                self.assertEqual(code, 1)
                self.assertTrue(any("exactly once" in p for p in report["problems"]))

    def test_changed_guide_output_fails(self):
        self.page.write_text(self.guide(output="different\n"), encoding='utf-8', newline='')
        code, report, _ = self.run_showcase()
        self.assertEqual(code, 1)
        self.assertTrue(any("output differs" in p for p in report["problems"]))

    def test_empty_source_is_reported_without_crashing(self):
        self.program.write_text("", encoding='utf-8', newline='')
        code, report, _ = self.run_showcase()
        self.assertEqual(code, 1)
        self.assertTrue(any("first line" in p for p in report["problems"]))

    def test_missing_main_or_tests_fails(self):
        for source in ('// accept\nfunc main() {}\n', '// accept\ntest "x" { expect true }\n'):
            with self.subTest(source=source):
                self.program.write_text(source, encoding='utf-8', newline='')
                self.page.write_text(self.guide(source=source), encoding='utf-8', newline='')
                code, report, _ = self.run_showcase()
                self.assertEqual(code, 1)
                self.assertTrue(any("main and tests" in p for p in report["problems"]))

    def test_backend_failure_fails_the_showcase(self):
        self.assertEqual(self.run_showcase(backend_ok=False)[0], 1)

    def test_quick_gate_keeps_full_showcase_and_one_owning_shard(self):
        self.assertIn("showcase", [s[0] for s in gate.tier_steps("quick")])
        self.assertNotIn("showcase", gate.QUICK_FORMS)
        # it builds natively, so never beside the build check, which deletes the shared runtimes (D-2265)
        self.assertLess(gate.PHASE_OF.get("showcase", gate.INDEPENDENT), gate.PHASE_OF["build"])
        shards = gate.plan_shards("quick", 14, 3, 100)
        self.assertEqual(sum(name == "showcase" and role == "own" for shard in shards
                             for name, _, _, role in shard), 1)


class OrdersShowcase(unittest.TestCase):
    def test_orders_are_discovered_once_without_treating_pricing_as_an_app(self):
        packages = showcase.showcase_packages(showcase.ROOT / 'examples/showcase')
        self.assertEqual(sum(p.name == 'v0.6.0-orders' for p in packages), 1)
        self.assertFalse(any(p.name.startswith('pricing') for p in packages))

    def test_orders_fail_on_output_exit_lock_or_view_divergence(self):
        package = showcase.ROOT / 'examples/showcase/v0.6.0-orders'
        expected = (package / 'orders.stdout').read_text(encoding='utf-8')
        view = (package / 'architecture.txt').read_text(encoding='utf-8')
        def run(cmd, **kwargs):
            if 'lock' in cmd:
                target = Path(cmd[cmd.index('lock') + 1])
                if '--check' not in cmd:
                    (target / 'fortis.lock').write_text((package / 'orders/fortis.lock').read_text(encoding='utf-8'), encoding='utf-8', newline='')
                return 0, '', ''
            if 'view' in cmd:
                return 0, view, ''
            if 'check' in cmd or 'build' in cmd:
                return 0, '', ''
            self.assertEqual(kwargs['env'], {'FORTIS_DEV_ROOT': str(kwargs['cwd'])})
            self.assertTrue(Path(kwargs['cwd']).is_dir())
            return 0, expected, ''
        for fault in ('none', 'output', 'exit', 'lock', 'pins', 'writers', 'view', 'tests', 'build', 'check'):
            def faulty(cmd, **kwargs):
                code, out, err = run(cmd, **kwargs)
                if fault == 'lock' and 'lock' in cmd:
                    return 1, '', 'bad lock'
                if fault in ('pins', 'writers') and 'lock' in cmd and '--check' not in cmd:
                    if fault == 'pins' or cmd[0] == docset.FORTISC:
                        target = Path(cmd[cmd.index('lock') + 1]) / 'fortis.lock'
                        target.write_text(target.read_text(encoding='utf-8') + '  extra@1.0.0: changed\n', encoding='utf-8', newline='')
                if fault in ('build', 'check') and fault in cmd:
                    return 1, '', 'refused'
                if fault == 'view' and 'view' in cmd:
                    return 0, 'wrong view', ''
                if out == expected:
                    if fault == 'output':
                        return 0, 'wrong output', ''
                    if fault == 'exit':
                        return 1, expected, ''
                return code, out, err
            with self.subTest(fault=fault), patch.object(docset, 'run', side_effect=faulty), \
                    patch.object(docset, 'run_tests', return_value=(fault != 'tests', 'test verdict', '')):
                row = showcase.judge_orders(package)
                self.assertEqual(row['ok'], fault == 'none')


class QuotesShowcase(unittest.TestCase):
    def test_both_web_guides_show_the_exact_served_handler(self):
        source = (showcase.ROOT / 'examples/showcase/v0.7.0-quotes/src/service.ft').read_text(encoding='utf-8')
        for mode in ('guide', 'agent'):
            self.assertIn(source, (showcase.ROOT / f'docs/{mode}/web-service.md').read_text(encoding='utf-8'))

    def test_quotes_are_discovered_and_pin_each_backend(self):
        package = showcase.ROOT / 'examples/showcase/v0.7.0-quotes'
        self.assertIn(package, showcase.showcase_packages(package.parent))
        expected = (package / 'quotes.stdout').read_text(encoding='utf-8')
        for fault in ('none', 'exit', 'output'):
            def run(cmd, **kwargs):
                if '--backend' in cmd:
                    return (1 if fault == 'exit' else 0), ('wrong' if fault == 'output' else expected), ''
                return 0, '', ''
            with self.subTest(fault=fault), patch.object(docset, 'run', side_effect=run) as invoked, \
                    patch.object(docset, 'run_tests', return_value=(True, 'pass', '')):
                row = showcase.judge_package(package)
                self.assertEqual(row['ok'], fault == 'none')
                served = [c.args[0][-1] for c in invoked.call_args_list if '--backend' in c.args[0]]
                self.assertEqual(served, list(docset.BACKENDS))


class LedgerShowcase(unittest.TestCase):
    def test_ledger_is_discovered_and_pins_each_backend(self):
        package = showcase.ROOT / 'examples/showcase/v0.8.0-ledger'
        self.assertIn(package, showcase.showcase_packages(package.parent))
        expected = (package / 'ledger.stdout').read_text(encoding='utf-8')
        for fault in ('none', 'exit', 'output'):
            def run(cmd, **kwargs):
                if '--backend' in cmd:
                    return (1 if fault == 'exit' else 0), ('wrong' if fault == 'output' else expected), ''
                return 0, '', ''
            with self.subTest(fault=fault), patch.object(docset, 'run', side_effect=run) as invoked, \
                    patch.object(docset, 'run_tests', return_value=(True, 'pass', '')):
                row = showcase.judge_package(package)
                self.assertEqual(row['ok'], fault == 'none')
                ran = [c.args[0][-1] for c in invoked.call_args_list if '--backend' in c.args[0]]
                self.assertEqual(ran, list(docset.BACKENDS))

    def test_ledger_uses_the_v08_library(self):
        # The release check's item 6: the showcase uses Decimal operators, an ordered map, a fixed list, a variant
        # map, Text.nfc and fortis.numeric.math.
        source = (showcase.ROOT / 'examples/showcase/v0.8.0-ledger/src/ledger.ft').read_text(encoding='utf-8')
        for used in ('Text.nfc(', 'Text.upper(', 'OrderedMap[', 'FixedList[', 'VariantMap[', 'pow(', ' or fail'):
            self.assertIn(used, source)
        self.assertNotIn('Decimal.add(', source)
