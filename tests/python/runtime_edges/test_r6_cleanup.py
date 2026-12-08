"""D-1450/1451, D-1455/1456: abandoned aspect results, and defects during scope exit and join."""
import unittest
from support import ROOT
from runtime_edges.context import checked_runtime
from execute_check import REPORTS, MARK, reports_match
from interpreter.eval import Interpreter
from interpreter.executor import DefectSignal, TaskVal


class CleanupCompletion(unittest.TestCase):
    def test_replaced_trivial_results_do_not_add_cleanup_events(self):
        for name in ['exec_e3_failures_aspect_outer_hook_to_inner_handler',
                     'exec_e3_failures_aspect_method_outer_hook_to_inner_handler']:
            with self.subTest(case=name):
                path = ROOT / 'conformance/programs' / (name + '.ft')
                runtime = checked_runtime(path.read_text(encoding='utf-8'), str(path))
                self.assertEqual(runtime.run_main([]), 0)
                self.assertEqual(runtime.trace, [])

    def test_weave_and_scope_completion_matrix(self):
        for path in sorted([*(ROOT / 'conformance/programs').glob('exec_r6_*.ft'),
                            *(ROOT / 'conformance/programs').glob('exec_r7_*.ft')]):
            with self.subTest(case=path.stem):
                source = path.read_text(encoding='utf-8')
                runtime = checked_runtime(source, str(path))
                expected = MARK.search(source).group(1)
                if expected.startswith('defect:'):
                    with self.assertRaises(DefectSignal):
                        runtime.run_main([])
                    self.assertEqual(runtime.out, [])
                else:
                    code = runtime.run_main([])
                    actual = '|'.join(runtime.out + (['fail:' + runtime.reports[-1]['code']] if code else []))
                    self.assertEqual(actual, expected)
                self.assertTrue(reports_match(REPORTS.search(source).group(1), runtime.reports), runtime.reports)
                if 'function_' in path.stem or 'method_' in path.stem or path.stem.endswith('result_cleanup_defect'):
                    self.assertEqual(runtime.trace[:2], ['loans-end', 'drop Token'])

    def test_child_defect_names_its_task_once(self):
        child = TaskVal(None, "worker#3")
        child.error = DefectSignal("contract_violation")
        with self.assertRaises(DefectSignal) as raised:
            Interpreter.raise_child_defect(child)
        self.assertEqual(raised.exception.task, "worker#3")
        parent = TaskVal(None, "parent#1")
        parent.error = raised.exception
        with self.assertRaises(DefectSignal) as again:
            Interpreter.raise_child_defect(parent)
        self.assertEqual(again.exception.task, "worker#3")     # the origin survives enclosing joins
        failed = TaskVal(None, "boom#2")
        failed.error = RuntimeError("an ordinary failure is left to the caller")
        Interpreter.raise_child_defect(failed)
