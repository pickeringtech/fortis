"""X-813: output progress depends on queue submission, never sink readiness."""
import io
import threading
import unittest
import support
from interpreter.output import Output


class OutputTests(unittest.TestCase):
    def test_held_sink_preserves_order_without_stopping_executor(self):
        entered, release, completed = (threading.Event() for _ in range(3))
        seen = []
        def sink(stream, text):
            if not seen:
                entered.set()
                if not release.wait(5):
                    raise AssertionError('test did not release sink')
            seen.append((stream, text))
        output = Output(sink)
        output.write('stdout', 'before\n', wait=False)
        self.assertTrue(entered.wait(5))
        def executor():
            output.write('stderr', 'record\n', wait=False)
            output.write('stdout', 'after\n', wait=False)
            completed.set()
        task = threading.Thread(target=executor)
        task.start()
        progressed = completed.wait(5)
        release.set()
        task.join(5)
        output.flush()
        output.close()
        self.assertTrue(progressed)
        self.assertFalse(task.is_alive())
        self.assertEqual(seen, [('stdout', 'before\n'), ('stderr', 'record\n'), ('stdout', 'after\n')])

    def test_synchronous_acknowledgement_and_drain(self):
        sink = io.StringIO()
        output = Output(lambda _, text: sink.write(text))
        output.write('stdout', 'a', wait=True)
        self.assertEqual(sink.getvalue(), 'a')
        output.write('stderr', 'b', wait=False)
        output.flush()
        output.close()
        self.assertEqual(sink.getvalue(), 'ab')

    def test_cancelled_task_and_completion_keep_executor_context(self):
        from types import SimpleNamespace
        from interpreter import output
        from interpreter.executor import Scheduler
        seen = []
        scheduler = Scheduler.__new__(Scheduler)
        scheduler.it = SimpleNamespace(
            not_started=lambda _, where: seen.append(('not_started', getattr(output._local, 'depth', 0))),
            task_completion=lambda _: seen.append(('completion', getattr(output._local, 'depth', 0))))
        scheduler.trace = lambda _: None
        scheduler.progress = 0
        scheduler._pick_next = lambda _: None
        wake = threading.Event()
        wake.set()
        task = SimpleNamespace(wake=wake, cancelled=True, future=object(), name='cancelled', detached=True, trace_context=None, deadline=None)
        scheduler._body(task)
        self.assertEqual([name for name, _ in seen], ['not_started', 'completion'])
        self.assertTrue(all(depth > 0 for _, depth in seen), seen)

    def test_sink_errors_reach_the_draining_boundary(self):
        def broken(_stream, _text):
            raise BrokenPipeError('closed output')
        output = Output(broken)
        output.write('stdout', 'line', wait=False)
        with self.assertRaisesRegex(BrokenPipeError, 'closed output'):
            output.flush()
        with self.assertRaises(BrokenPipeError):
            output.close()
        self.assertFalse(output.thread.is_alive())
