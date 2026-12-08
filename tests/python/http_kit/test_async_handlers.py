"""Async handler dispatch uses the same request values and restores the caller's task."""
import unittest
from support import ROOT
from interpreter.eval import Interpreter
from interpreter.http_host import ProgramHost


class AsyncHandlers(unittest.TestCase):
    def test_async_function_response_and_scheduler_isolation(self):
        path = ROOT / 'conformance/programs/http_async_dispatch_served.ft'
        it = Interpreter(path.read_text(encoding='utf-8'), str(path))
        head, body = it.funcs['testBook']
        state = it.call(head, body, [(None, True)], None, None)
        host = ProgramHost(it, state)
        original = it.sched
        for _ in range(2):
            response = host.dispatch('GET', '/release').response
            self.assertEqual((response.status, response.body), (200, '"1.4.0"'))
            self.assertIs(it.sched, original)
            self.assertFalse(original.main.cancelled)

    def test_deadline_unwinds_nested_future_and_restores_the_caller(self):
        import time
        from interpreter import request_limits as limits
        source = '''import fortis.host { Clock }
import fortis.http.server { PublicApi, RequestContext, get }
async func wait(clock: Clock, request: RequestContext) {
  defer { request.log.info("inner cleanup") }
  await clock.sleep(60s)
}
class State {
  clock: Clock
  @get("/wait")
  export PublicApi async func wait(self, request: RequestContext) Int {
    defer { request.log.info("outer cleanup") }
    await wait(self.clock, request)
    return 7
  }
}
application App { state: State
 routes: [State.wait]
}
'''
        from interpreter.values import Capability, Instance
        it = Interpreter(source, 'async.ft')
        it.json_out = True
        host = ProgramHost(it, Instance(it.classes['State'], {'clock': Capability('clock')}))
        original = it.sched
        from interpreter import dispatch
        with limits.activate(time.monotonic_ns() + 100_000_000):
            with self.assertRaises(dispatch.HandlerFailed) as failed:
                host.call(0, [dispatch.Context()], 'deadline', '/wait')
        self.assertEqual(failed.exception.code, 'http.timeout')
        self.assertEqual([r['message'] for r in it.reports if r.get('kind') == 'log'], ['inner cleanup', 'outer cleanup'])
        self.assertIs(it.sched, original)
        self.assertFalse(original.main.cancelled)

    def test_d1872_a_handler_on_its_own_thread_leaves_main_its_scheduler(self):
        """A request's handler runs on the request's thread as a task of its own (D-2036). `main`, which evaluates
        beside a handler still running after the shutdown deadline, keeps the program's scheduler and its own task
        throughout: the handler's scheduler is its thread's alone (D-1872)."""
        import threading
        from interpreter.values import Instance
        for kind in ('sync', 'async'):
            with self.subTest(kind=kind):
                path = ROOT / f'conformance/programs/http_{kind}_forms_matrix_served.ft'
                it = Interpreter(path.read_text(encoding='utf-8'), str(path))
                host = ProgramHost(it, Instance(it.classes['State'], {}))
                program = it.sched
                inside, release, seen, answers = threading.Event(), threading.Event(), {}, []
                call = it.call

                def held(*args):
                    if not inside.is_set():                  # the handler's own call, not the calls it makes
                        seen['task'] = it.sched.current.name
                        inside.set()
                        release.wait(30)
                    return call(*args)

                it.call = held
                request = threading.Thread(target=lambda: answers.append(host.dispatch('GET', '/functionPlainGet').response))
                request.start()
                try:
                    self.assertTrue(inside.wait(30))
                    self.assertIs(it.sched, program)
                    self.assertIs(it.sched.current, program.main)
                finally:
                    release.set()
                    request.join(30)
                self.assertEqual(seen['task'], 'request')
                self.assertEqual(answers[0].body, '1')
                self.assertIs(it.sched, program)

    def test_expired_request_never_enters_its_async_handler(self):
        import time
        from interpreter import request_limits as limits
        from interpreter.values import Instance
        source = '''import fortis.http.server { PublicApi, RequestContext, get }
class State {
  @get("/expired")
  export PublicApi async func expired(self, request: RequestContext) Int {
    request.log.info("started")
    defer { request.log.info("deferred") }
    return 7
  }
}
application App { state: State
 routes: [State.expired]
}
'''
        it = Interpreter(source, 'expired.ft')
        it.json_out = True
        host = ProgramHost(it, Instance(it.classes['State'], {}))
        with limits.activate(time.monotonic_ns() - 1):
            response = host.dispatch('GET', '/expired').response
        self.assertEqual(response.status, 503)
        self.assertFalse([r for r in it.reports if r.get('kind') == 'log'])

    def test_observe_property_records_the_same_frame_for_sync_and_async(self):
        for kind in ('sync', 'async'):
            path = ROOT / f'conformance/programs/http_{kind}_forms_matrix_served.ft'
            it = Interpreter(path.read_text(encoding='utf-8'), str(path))
            it.json_out = True
            from interpreter.values import Instance
            host = ProgramHost(it, Instance(it.classes['State'], {}))
            from unittest.mock import patch
            with patch('interpreter.telemetry.diagnostic_values', return_value=True):
                response = host.dispatch('GET', '/functionPlainGet').response
            self.assertEqual(response.body, '1')
            frames = [r for r in it.reports if r.get('kind') == 'observation-frame']
            self.assertEqual(len(frames), 1)
            self.assertEqual(frames[0]['fields'], {'value': '1'})
            self.assertEqual(frames[0]['outcome'], 'success')

    def test_fallback_reports_once_and_uses_its_declared_status(self):
        from interpreter.values import Instance
        for kind in ('sync', 'async'):
            path = ROOT / f'conformance/programs/http_{kind}_forms_matrix_served.ft'
            it = Interpreter(path.read_text(encoding='utf-8'), str(path))
            host = ProgramHost(it, Instance(it.classes['State'], {}))
            response = host.dispatch('GET', '/fallback', fresh_id='fallback').response
            self.assertEqual(response.status, 503)
            self.assertIn(("Content-Type", "application/problem+json"), response.headers)
            reports = [r for r in it.reports if r.get('kind') == 'runtime-failure']
            self.assertEqual(len(reports), 1)
            self.assertEqual(reports[0]['code'], 'test.missing')
