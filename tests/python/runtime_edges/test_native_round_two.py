"""Reference behaviour for the native round-two lowering regressions."""
import unittest
from support import ROOT
from runtime_edges.context import checked_runtime


class NativeRoundTwo(unittest.TestCase):
    def run_case(self, name, known=False):
        path = ROOT / 'conformance' / ('known-defects' if known else 'programs') / (name + '.ft')
        runtime = checked_runtime(path.read_text(encoding='utf-8'), str(path))
        self.assertEqual(runtime.run_main([]), 0)
        return runtime

    def test_bound_join_disposes_successes_in_operand_order(self):
        rt = self.run_case('task_cancel_bound_nested_join')
        self.assertEqual([r['message'] for r in rt.reports], ['fast', 'mid'])
        self.assertEqual(rt.out, ['end'])
        self.assertEqual([t for t in rt.trace if t.startswith('launch ')],
                         ['launch both#1', 'launch fast#2', 'launch mid#3', 'launch slow#4'])

    def test_bound_join_reports_failure_after_earlier_owned_result(self):
        rt = self.run_case('task_cancel_bound_nested_join_failure')
        self.assertEqual([r['kind'] for r in rt.reports], ['log', 'runtime-failure'])
        self.assertEqual(rt.reports[0]['message'], 'fast')
        self.assertEqual((rt.reports[1]['code'], rt.reports[1]['reported_by']), ('join.mid', 'abandoned'))

    def test_factory_returns_the_launched_callable(self):
        self.assertEqual(self.run_case('task_blocking_wrapped_value').out, ['1'])
        self.assertEqual(self.run_case('task_cancel_recursive_wrapper').out, ['-1 4'])

    def test_synchronous_dynamic_checkpoint_unwinds_every_frame(self):
        self.assertEqual(self.run_case('d1575_dynamic_checkpoint_method', known=True).out,
                         ['recovered -1 cleaned 2'])
