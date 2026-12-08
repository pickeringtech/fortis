"""v1.0 stream F4: the executor's checkpoint parking (D-1619), never-started tasks' owned values (D-1603, D-1605),
`move self` (D-1604), a contended `await m.lock()` (D-1614) and a served handler's detached tasks (D-1834)."""
import time
import unittest
from types import SimpleNamespace
from support import ROOT
from runtime_edges.context import checked_runtime
from execute_check import MARK, REPORTS, TRACE, reports_match
from interpreter import intrinsics
from interpreter.executor import Scheduler, TaskVal
from interpreter.values import Failure


def scheduler():
    return Scheduler(SimpleNamespace(trace=[]))


def task(sched, name, state, **kw):
    t = TaskVal(None, name)
    t.state = state
    for k, v in kw.items():
        setattr(t, k, v)
    sched.all.append(t)
    return t


class Parking(unittest.TestCase):
    """`_runnable`: a task parked at `checkpoint()` runs only when no other task can (X-1151; D-1619)."""

    def test_a_ready_task_runs_before_a_parked_one(self):
        sched = scheduler()
        parked = task(sched, 'work#1', 'suspended', yield_mark=0)
        ready = task(sched, 'quick#2', 'ready')
        sched.current = parked
        self.assertIs(sched._runnable(), ready)

    def test_a_stale_parked_task_goes_before_time_advances(self):
        sched = scheduler()
        a = task(sched, 'work#1', 'suspended', yield_mark=0)
        b = task(sched, 'work#2', 'suspended', yield_mark=1)
        sched.main.state, sched.main.sleep_until = 'suspended', 5_000_000
        sched.progress = 1
        sched.current = b
        self.assertIs(sched._runnable(), a)
        self.assertEqual(sched.now, 0)

    def test_when_every_parked_task_is_fresh_time_advances_to_the_sleeper(self):
        sched = scheduler()
        a = task(sched, 'work#1', 'suspended', yield_mark=3)
        sched.main.state, sched.main.sleep_until = 'suspended', 5_000_000
        sched.progress = 3
        sched.current = a
        self.assertIs(sched._runnable(), sched.main)
        self.assertEqual((sched.now, sched.progress), (5_000_000, 4))
        self.assertEqual(sched.it.trace, ['time 5ms'])

    def test_a_woken_child_runs_before_main_and_before_parked_work(self):
        sched = scheduler()
        a = task(sched, 'work#1', 'suspended', yield_mark=2)
        child = task(sched, 'tick#2', 'suspended', sleep_until=1_000_000)
        sched.main.state, sched.main.sleep_until = 'suspended', 1_000_000
        sched.progress = 2
        sched.current = a
        self.assertIs(sched._runnable(), child)

    def test_without_a_sleeper_parked_work_takes_turns(self):
        sched = scheduler()
        a = task(sched, 'work#1', 'suspended', yield_mark=0)
        b = task(sched, 'work#2', 'suspended', yield_mark=0)
        c = task(sched, 'work#3', 'suspended', yield_mark=0)
        sched.current = b
        self.assertIs(sched._runnable(), c)
        sched.current = c
        self.assertIs(sched._runnable(), a)

    def test_a_cancelled_parked_task_is_not_held_back(self):
        sched = scheduler()
        parked = task(sched, 'work#1', 'suspended', yield_mark=0)
        self.assertTrue(sched._parked(parked))
        parked.cancelled = True
        self.assertFalse(sched._parked(parked))
        sched.main.state, sched.main.waiting_on = 'suspended', parked
        sched.current = sched.main
        self.assertIs(sched._runnable(), parked)

    def test_progress_counts_launches_and_cancellations_not_yields(self):
        sched = scheduler()
        sched.it.not_started = lambda *a: None
        from interpreter.executor import FutureVal
        t = sched.launch(FutureVal('work', None, None, None, False), None, 'blocking')
        self.assertEqual(sched.progress, 1)
        sched.cancel(t)
        sched.cancel(t)
        self.assertEqual(sched.progress, 2)

    def test_has_task_knows_only_its_own(self):
        sched, other = scheduler(), scheduler()
        mine = task(sched, 'a#1', 'running')
        self.assertTrue(sched.has_task(mine))
        self.assertTrue(sched.has_task(sched.main))
        self.assertFalse(sched.has_task(other.main))
        self.assertFalse(sched.has_task(None))


class Locks(unittest.TestCase):
    """`await m.lock()` waits for another task of its executor, and fails `mutex.deadlock` otherwise (X-1153)."""

    def setUp(self):
        self.it = SimpleNamespace(sched=scheduler(), held_guards=[])

    def test_a_free_lock_is_taken_by_the_current_task(self):
        m = intrinsics.MutexVal(5)
        g = intrinsics.mutex_lock(self.it, m, [])
        self.assertIsInstance(g, intrinsics.GuardVal)
        self.assertIs(g.task, self.it.sched.current)
        self.assertTrue(m.held)

    def test_the_holder_itself_gets_mutex_deadlock(self):
        m = intrinsics.MutexVal(5)
        intrinsics.mutex_lock_blocking(self.it, m, [])
        again = intrinsics.mutex_lock(self.it, m, [])
        self.assertIsInstance(again, Failure)
        self.assertEqual(again.code, 'mutex.deadlock')

    def test_a_holder_of_another_executor_could_never_give_way(self):
        m = intrinsics.MutexVal(5)
        foreign = TaskVal(None, 'request')
        m.held = True
        self.it.held_guards.append(intrinsics.GuardVal(m, foreign))
        self.assertEqual(intrinsics.mutex_lock(self.it, m, []).code, 'mutex.deadlock')

    def test_a_waiting_task_can_run_once_the_lock_is_free(self):
        sched = scheduler()
        m = intrinsics.MutexVal(5, held=True)
        waiter = task(sched, 'taker#2', 'suspended', waiting_lock=m)
        self.assertFalse(sched._can_run(waiter))
        m.held = False
        self.assertTrue(sched._can_run(waiter))


def run_fixture(test, name):
    path = ROOT / 'conformance/programs' / f'v10f4_{name}.ft'
    source = path.read_text(encoding='utf-8')
    runtime = checked_runtime(source, str(path))
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual('|'.join(runtime.out), MARK.search(source).group(1))
    trace = TRACE.search(source)
    if trace:
        test.assertEqual('|'.join(runtime.trace), trace.group(1).strip())
    reports = REPORTS.search(source)
    if reports:
        test.assertTrue(reports_match(reports.group(1), runtime.reports), runtime.reports)
    return runtime


class Programs(unittest.TestCase):
    """Each item's programs, on the interpreter: output, schedule and records."""

    def test_d1619_loops_on_checkpoint_are_cancelled(self):
        for name in ['checkpoint_sleeping_parent', 'checkpoint_unstarted_sibling', 'checkpoint_two_loops_sleeper',
                     'checkpoint_parallel_sleeper', 'checkpoint_nested_scope', 'checkpoint_finite_sleeper']:
            with self.subTest(name=name):
                run_fixture(self, name)

    def test_d1603_d1605_a_never_started_task_consumes_what_it_owns_newest_first(self):
        for name in ['unstarted_abandon_call', 'unstarted_blocking_capture', 'unstarted_scope_fail',
                     'unstarted_blocking_scope_fail', 'unstarted_order', 'started_order', 'unstarted_receiver_order',
                     'unstarted_parallel_call']:
            with self.subTest(name=name):
                runtime = run_fixture(self, name)
                failures = [r for r in runtime.reports if r['kind'] == 'runtime-failure']
                self.assertTrue(all(r['reported_by'] == 'abandoned' for r in failures), failures)

    def test_d1604_move_self_hands_the_receiver_on(self):
        for name in ['move_self_local', 'move_self_capture', 'move_self_capture_detach']:
            with self.subTest(name=name):
                run_fixture(self, name)

    def test_d1613_d1614_wake_order_and_lock_waits(self):
        for name in ['tie_child_before_main', 'tie_join_abandon', 'tie_join_abandon_late', 'lock_waits_for_pool',
                     'lock_waits_report', 'lock_waiter_cancelled', 'lock_two_waiters', 'lock_bound_future']:
            with self.subTest(name=name):
                run_fixture(self, name)


class ServedDetach(unittest.TestCase):
    """D-1834 (X-1154): a served async handler's detached tasks run on the request's executor under the supervisor."""

    def host(self):
        from interpreter.eval import Interpreter
        from interpreter.http_host import ProgramHost
        from interpreter.values import Capability, Instance
        path = ROOT / 'conformance/programs/http_detach_served.ft'
        it = Interpreter(path.read_text(encoding='utf-8'), str(path))
        it.json_out = True
        late = it.call(*it.funcs['fresh'], [(None, Capability('supervisor'))], None, None)
        return it, ProgramHost(it, late)

    def test_detached_work_completes_before_the_request_ends(self):
        it, host = self.host()
        original = it.sched
        self.assertEqual(host.dispatch('GET', '/work/3').response.body, '0')
        self.assertEqual(host.dispatch('GET', '/bump').response.body, '0')
        self.assertEqual(host.dispatch('GET', '/late').response.body, '2')
        done = [(r['task'], r['outcome']) for r in it.reports if r.get('kind') == 'task-completion']
        self.assertEqual(done, [('work#1', 'Completed'), ('bump#1', 'Completed')])
        self.assertIs(it.sched, original)

    def test_past_the_deadline_detached_work_is_cancelled_and_recorded(self):
        from interpreter import dispatch, request_limits as limits
        it, host = self.host()
        with limits.activate(time.monotonic_ns() + 100_000_000):
            try:
                host.call(0, [1_000_000_000], 'deadline', '/work/{n}')
            except dispatch.HandlerFailed as failed:
                self.assertEqual(failed.code, 'http.timeout')
        done = [(r['task'], r['outcome']) for r in it.reports if r.get('kind') == 'task-completion']
        self.assertEqual(done, [('work#1', 'Cancelled')])
        self.assertEqual(host.dispatch('GET', '/late').response.body, '0')


if __name__ == '__main__':
    unittest.main()
