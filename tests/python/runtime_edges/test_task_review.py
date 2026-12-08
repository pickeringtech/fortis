"""Review round 1: owned task results and launched composite futures (D-1535..1538)."""
import unittest
from types import SimpleNamespace
from support import ROOT
from runtime_edges.context import checked_runtime
from interpreter.executor import DefectSignal, JoinVal, SleepVal, TaskVal
from interpreter.values import EnumValue, Failure, Instance, LentRecord, LentTuple, ListVal, OutcomeSuccess


class TaskReview(unittest.TestCase):
    def runtime(self, name):
        path = ROOT / 'conformance/programs' / f'task_review_{name}.ft'
        return checked_runtime(path.read_text(encoding='utf-8'), str(path))

    def test_join_cancellation_waits_before_destroying_results(self):
        runtime = self.runtime('join_order')
        self.assertEqual(runtime.run_main([]), 0)
        self.assertEqual([r['message'] for r in runtime.reports], ['slow deferred', 'destroyed'])

    def test_join_cancellation_defect_precedes_result_cleanup(self):
        runtime = self.runtime('join_order_defect')
        with self.assertRaises(DefectSignal) as raised:
            runtime.run_main([])
        self.assertEqual(raised.exception.kind, 'contract_violation')
        self.assertEqual(raised.exception.task, 'slow#3')

    def test_cancelled_join_consumes_wrapped_failure(self):
        runtime = self.runtime('join_wrapped')
        self.assertEqual(runtime.run_main([]), 0)
        self.assertEqual([(r['code'], r['reported_by']) for r in runtime.reports], [('probe.bad', 'abandoned')])

    def test_supervisor_consumes_failed_async_and_blocking_results(self):
        for case in ['detach_failure', 'detach_blocking']:
            with self.subTest(case=case):
                runtime = self.runtime(case)
                self.assertEqual(runtime.run_main([]), 0)
                self.assertEqual([r['kind'] for r in runtime.reports], ['task-completion', 'runtime-failure'])
                self.assertEqual(runtime.reports[1]['reported_by'], 'supervisor')
                self.assertEqual(runtime.reports[1]['task'], 'work#1')

    def test_launch_composite_futures_bound_inline_and_nested(self):
        for case, expected in [('launch_join', '1 2'), ('launch_join_inline', '1 2'), ('launch_join_nested', '1 2 3'), ('launch_join_cold', 'end')]:
            with self.subTest(case=case):
                runtime = self.runtime(case)
                self.assertEqual(runtime.run_main([]), 0)
                self.assertEqual(runtime.out, [expected])
                self.assertEqual(runtime.trace[0], 'launch join#1')

    def test_completed_result_consumer_walks_only_owned_parts(self):
        runtime = checked_runtime('func main() {}', 'consume.ft')
        cls = SimpleNamespace(name='Wrapped', cleanup=None, implements=[], methods={})
        values = [Instance(cls, {'r': Failure('class')}),
                  EnumValue('Choice', 'One', {'r': Failure('enum')}),
                  LentTuple((Failure('tuple'), Failure('loan')), {1}),
                  LentRecord({'r': Failure('record'), 'loan': Failure('loan')}, {'loan'}),
                  ListVal([Failure('list')]), OutcomeSuccess(Failure('success'))]
        runtime.abandon_join_result(tuple(values))
        self.assertEqual([r['code'] for r in runtime.reports], ['class', 'enum', 'tuple', 'record', 'list', 'success'])

    def test_launched_join_cancelled_before_start_has_a_lifecycle(self):
        runtime = checked_runtime('func main() {}', 'cold-join.ft')
        future = JoinVal([SleepVal(1), SleepVal(2)])
        task = runtime.sched.launch(future, None)
        runtime.sched.cancel(task)
        runtime.sched.block_until(task)
        self.assertEqual(task.completion, 'Cancelled')
        self.assertEqual(runtime.reports[0]['function'], 'join')

    def test_supervisor_consumes_once_even_when_detached_after_completion(self):
        runtime = checked_runtime('func main() {}', 'done.ft')
        task = TaskVal(None, 'done#1')
        task.state = 'done'
        task.result = Failure('late')
        runtime.sched.detach(task)
        runtime.sched.drain_detached()
        runtime.sched.drain_detached()
        self.assertEqual([r['kind'] for r in runtime.reports], ['task-completion', 'runtime-failure'])
        self.assertEqual(runtime.reports[1]['task'], 'done#1')

    def test_supervisor_failure_schema_validates_task(self):
        from interpreter import records
        runtime = checked_runtime('func main() {}', 'record.ft')
        runtime.emit_report(Failure('record'), 'supervisor')
        report = runtime.reports[0]
        self.assertIs(records.validate(report), report)
        with self.assertRaises(records.RecordError):
            records.validate({**report, 'task': 1})

    def test_refused_detach_does_not_emit_a_successful_detach_event(self):
        from interpreter.executor import SCOPE_BOUND
        runtime = checked_runtime('func main() {}', 'full-supervisor.ft')
        runtime.sched.detached = [None] * SCOPE_BOUND
        with self.assertRaises(DefectSignal) as raised:
            runtime.sched.detach(TaskVal(None, 'overflow#257'))
        self.assertEqual(raised.exception.kind, 'out_of_memory')
        self.assertEqual(runtime.trace, [])

    def test_aggregate_and_disposal_paths(self):
        from execute_check import MARK, REPORTS, reports_match
        # `join_map` is a rejection since D-1660 (X-1181): a Map cannot be filled with outcomes
        for case in ['join_record', 'join_enum', 'join_tuple', 'join_list',
                     'join_optional', 'join_generic', 'join_generic_forward', 'join_cleanup', 'join_abandonable', 'detach_owned',
                     'detach_wrapped', 'detach_abandonable', 'detach_completed', 'abandon_wrapped', 'scope_wrapped']:
            with self.subTest(case=case):
                path = ROOT / 'conformance/programs' / f'task_review_{case}.ft'
                source = path.read_text(encoding='utf-8')
                runtime = self.runtime(case)
                self.assertEqual(runtime.run_main([]), 0)
                self.assertEqual('|'.join(runtime.out), MARK.search(source).group(1))
                self.assertTrue(reports_match(REPORTS.search(source).group(1), runtime.reports), runtime.reports)

    def test_owned_transaction_result_is_abandoned(self):
        from unittest.mock import patch
        from interpreter import intrinsics
        runtime = checked_runtime('func main() {}', 'tx-result.ft')
        class Transaction:
            pass
        value = Transaction()
        with patch.object(intrinsics.data, 'Tx', Transaction), patch.object(intrinsics, 'data_rollback') as rollback:
            runtime.abandon_join_result(value)
        rollback.assert_called_once_with(runtime, value, [])
        self.assertEqual(runtime.trace, ['abandon Tx'])

    def test_round2_supervisor_disposal_defect_has_detached_identity(self):
        for case in ['supervisor_cleanup', 'late_cleanup']:
            path = ROOT / 'conformance/programs' / f'task_consumer_{case}.ft'
            runtime = checked_runtime(path.read_text(encoding='utf-8'), str(path))
            self.assertEqual(runtime.run_main([]), 0)
            self.assertEqual(runtime.out, ['end'])
            self.assertEqual([r['kind'] for r in runtime.reports], ['task-completion', 'log', 'defect'])
            self.assertEqual(runtime.reports[-1]['task'], 'work#1')
            self.assertEqual(runtime.reports[-1]['class'], 'runtime_invariant')

    def test_round2_owned_callable_environments(self):
        for case in ['closure', 'cold']:
            path = ROOT / 'conformance/programs' / f'task_consumer_{case}.ft'
            runtime = checked_runtime(path.read_text(encoding='utf-8'), str(path))
            self.assertEqual(runtime.run_main([]), 0)
            self.assertEqual([(r['code'], r['reported_by']) for r in runtime.reports], [('probe.bad', 'abandoned')])

    def test_round2_environment_matrix(self):
        from execute_check import MARK, REPORTS, reports_match, TRACE
        for path in sorted((ROOT / 'conformance/programs').glob('task_consumer_*.ft')):
            with self.subTest(case=path.stem):
                source = path.read_text(encoding='utf-8')
                if source.startswith('// reject:'):
                    continue                # the map shapes are rejections since D-1660 (X-1181)
                runtime = checked_runtime(source, str(path))
                self.assertEqual(runtime.run_main([]), 0)
                self.assertEqual('|'.join(runtime.out), MARK.search(source).group(1))
                self.assertTrue(reports_match(REPORTS.search(source).group(1), runtime.reports), runtime.reports)
                self.assertEqual('|'.join(runtime.trace), TRACE.search(source).group(1))

    def test_supervisor_disposal_normalises_stack_exhaustion(self):
        from unittest.mock import patch
        runtime = checked_runtime('func main() {}', 'supervisor-stack.ft')
        task = TaskVal(None, 'done#1')
        task.state = 'done'
        with patch.object(runtime, 'consume_task_result', side_effect=RecursionError()):
            runtime.sched.detach(task)
        self.assertEqual([r['kind'] for r in runtime.reports], ['task-completion', 'defect'])
        self.assertEqual(runtime.reports[-1]['class'], 'stack_exhaustion')
        self.assertEqual(runtime.reports[-1]['task'], 'done#1')
        self.assertIs(runtime.sched.current, runtime.sched.main)
