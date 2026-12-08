"""v0.7 R4: first defects, recursive joins and completed cancellation results."""
import unittest
from types import SimpleNamespace
from support import ROOT
from runtime_edges.context import checked_runtime
from execute_check import REPORTS, MARK, reports_match
from interpreter.eval import Interpreter
from interpreter.executor import DefectSignal, Scheduler, TaskVal


class Tasks(unittest.TestCase):
    def test_scheduler_join_keeps_defect_origin(self):
        it = SimpleNamespace(trace=[], raise_child_defect=Interpreter.raise_child_defect)
        sched = Scheduler(it)
        child = TaskVal(None, 'worker#1')
        child.state = 'done'
        child.error = DefectSignal('contract_violation')
        with self.assertRaises(DefectSignal) as caught:
            sched.join(child)
        self.assertEqual(getattr(caught.exception, 'task', None), 'worker#1')

    def test_r4_regressions(self):
        for case in ['first_task_defect', 'two_join_defects', 'nested_join',
                     'abandon_defect_name', 'join_cancel_failure', 'join_cancel_owned', 'nested_join_cancel']:
            with self.subTest(case=case):
                path = ROOT / 'conformance/programs' / f'exec_v07_{case}.ft'
                source = path.read_text(encoding='utf-8')
                runtime = checked_runtime(source, str(path))
                expected = MARK.search(source).group(1)
                if expected.startswith('defect:'):
                    with self.assertRaises(DefectSignal):
                        runtime.run_main([])
                    self.assertEqual(runtime.out, [])
                    self.assertFalse(any(task.thread and task.thread.is_alive() for task in runtime.sched.all if task.stopped))
                else:
                    self.assertEqual(runtime.run_main([]), 0)
                    self.assertEqual('|'.join(runtime.out), expected)
                records = REPORTS.search(source)
                if records:
                    self.assertTrue(reports_match(records.group(1), runtime.reports), runtime.reports)

    def test_detached_defect_stops_descendants_but_not_supervisor(self):
        source = '''import fortis.host { Console, Clock, Supervisor }
async func bad(clock: Clock) Int {
  await clock.sleep(1ms)
  injectDefect("contract_violation")
  return 1
}
async func slow(console: Console, clock: Clock) Int {
  await clock.sleep(10ms)
  console.print("too late")
  return 1
}
async func boundary(console: Console, clock: Clock) Int {
  scope tasks {
    let a = tasks.launch(bad(clock))
    let b = tasks.launch(slow(console, clock))
    await clock.sleep(20ms)
    return Int.wrappingAdd(await a, await b)
  }
}
async func main(console: Console, clock: Clock, supervisor: Supervisor) {
  scope tasks {
    let task = tasks.launch(boundary(console, clock))
    tasks.detach(move task, supervisor)
  }
  await clock.sleep(30ms)
  console.print("alive")
}
'''
        runtime = checked_runtime(source, 'detached.ft')
        self.assertEqual(runtime.run_main([]), 0)
        self.assertEqual(runtime.out, ['alive'])
        for task in runtime.sched.all:
            if task.stopped and task.thread is not None:
                self.assertFalse(task.thread.is_alive(), task.name)
                self.assertEqual(task.stack, [])

    def test_stopped_sibling_poisons_before_supervisor_resumes(self):
        source = '''
import fortis.host { Console, Clock, Supervisor }
func hold(m: owned Shared[Mutex[Int]]) {
  let h = m.lockBlocking() catch e {
    report e
    return
  }
  checkpoint()
  h.set(7)
}
async func bad() {
  injectDefect("contract_violation")
}
async func boundary(m: owned Shared[Mutex[Int]], clock: Clock) {
  scope tasks {
    let sibling = tasks.launchBlocking(fn once[move m]() { hold(move m) })
    let t = tasks.launch(bad())
    await clock.sleep(20ms)
    await t
    await sibling
  }
}
async func main(console: Console, clock: Clock, supervisor: Supervisor) {
  let m = Shared.create(Mutex.create(1))
  scope tasks {
    tasks.detach(tasks.launch(boundary(m.retain(), clock)), supervisor)
    await clock.sleep(30ms)
    let guard = await m.lock() catch e {
      console.print("${e.code}")
      report e
      return
    }
    console.print("unpoisoned")
  }
}
'''
        runtime = checked_runtime(source, 'poison-sibling.ft')
        self.assertEqual(runtime.run_main([]), 0)
        self.assertEqual(runtime.out, ['concurrency.poisoned'])
        self.assertFalse(any(task.thread and task.thread.is_alive() for task in runtime.sched.all if task.stopped))

class IntrinsicFutures(unittest.TestCase):
    def test_intrinsic_join_and_launch_cases(self):
        for path in sorted((ROOT / 'conformance/programs').glob('task_intrinsic_*.ft')):
            with self.subTest(path=path.name):
                source = path.read_text(encoding='utf-8')
                runtime = checked_runtime(source, str(path))
                self.assertEqual(runtime.run_main([]), 0)
                self.assertEqual('|'.join(runtime.out), MARK.search(source).group(1).strip())
                name = 'Clock.sleep' if 'clock.sleep' in source else 'Mutex.lock'
                self.assertIn(f'launch {name}#1', runtime.trace)

    def test_lock_is_cold_and_cancelled_intrinsics_do_not_run(self):
        from interpreter import intrinsics
        from interpreter.executor import SleepVal
        runtime = checked_runtime('func main() {}', 'cold.ft')
        mutex = intrinsics.MutexVal(1)
        lock = intrinsics.METHODS[('Mutex', 'lock')](runtime, mutex, [])
        self.assertFalse(mutex.held)
        for future in (lock, SleepVal(1_000_000)):
            task = runtime.sched.launch(future, None)
            runtime.sched.cancel(task)
            runtime.sched.block_until(task)
            self.assertEqual(task.completion, 'Cancelled')
            self.assertIn({'kind': 'task-lifecycle', 'function': future.fname,
                           'state': 'not_started', 'rule': 'LANG-12-03'}, runtime.reports)
        self.assertFalse(mutex.held)

    def test_synchronous_cancellation_runs_every_frame_cleanup(self):
        for path in sorted((ROOT / 'conformance/programs').glob('task_cancel_sync_*.ft')):
            with self.subTest(path=path.name):
                source = path.read_text(encoding='utf-8')
                runtime = checked_runtime(source, str(path))
                self.assertEqual(runtime.run_main([]), 0)
                self.assertEqual('|'.join(runtime.out), MARK.search(source).group(1).strip())
