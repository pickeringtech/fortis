"""v0.3 R4, DQ7 (X-933; docs/delivery/v0.3-dq7-shared-state.md): requests on real threads share the state only
through checked `Mutex` and atomics. A burst of concurrent requests against conformance/programs/dq7_mutex_field.ft's
`Mutex` counter, served by the interpreter's host, gives every count from 1 to the number sent exactly once; the VM
and native code run the same burst when W's adapters serve there."""
import contextlib
import http.client
import io
import os
import threading
import unittest

from support import ROOT
from interpreter import intrinsics, numeric, server
from interpreter.eval import Interpreter
from interpreter.test_capabilities import TestCapability

FIXTURE = os.path.join(str(ROOT), "conformance", "programs", "dq7_mutex_field.ft")
CLIENTS, EACH = 8, 12


def post(port, path):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
    try:
        c.request("POST", path, body=b"", headers={"Content-Length": "0"})
        r = c.getresponse()
        return r.status, r.read().decode("utf-8")
    finally:
        c.close()


class SharedState(unittest.TestCase):
    def test_dq7_a_burst_of_concurrent_requests_counts_each_exactly_once(self):
        it = Interpreter(open(FIXTURE, encoding="utf-8").read(), FIXTURE)
        head, body = it.classes["Tally"].methods["create"][:2]
        state = it.call(head, body, [], None, None)
        network = TestCapability("network", state={"loopback": True})
        rv = intrinsics.runtime_start(it, [network, None, 0, None, None, state, numeric.Dur.make(5_000_000_000)])
        port = rv.running.port()
        seen, errors = [], []
        lock = threading.Lock()

        def client():
            for _ in range(EACH):
                try:
                    status, text = post(port, "/hits")
                    with lock:
                        seen.append((status, text))
                except Exception as e:  # noqa: BLE001 (reported below)
                    with lock:
                        errors.append(repr(e))

        with contextlib.redirect_stderr(io.StringIO()):          # the access records
            threads = [threading.Thread(target=client) for _ in range(CLIENTS)]
            with server.outside():      # this test is the program: it waits outside the interpreter (D-1126)
                for t in threads:
                    t.start()
                for t in threads:
                    t.join(timeout=120)
            it.destroy(rv)
        self.assertEqual(errors, [])
        self.assertEqual({s for s, _ in seen}, {200})
        self.assertEqual(sorted(int(t) for _, t in seen), list(range(1, CLIENTS * EACH + 1)))


class Poisoning(unittest.TestCase):
    """X-952, D-1124: the guards a stopped task took (from the mark on) are released and their mutexes poisoned, so a
    later lock fails `concurrency.poisoned`; a guard taken before the mark keeps its lock, and a dropped guard leaves
    the list. fortis-vm's `a_stopped_task_poisons_the_mutexes_it_held` checks the same."""

    def test_a_stopped_task_poisons_the_mutexes_it_held(self):
        it = Interpreter(open(FIXTURE, encoding="utf-8").read(), FIXTURE)
        lock = intrinsics.METHODS[("Mutex", "lockBlocking")]
        before, during = intrinsics.MutexVal(1), intrinsics.MutexVal(2)
        kept = lock(it, before, [])
        mark = len(it.held_guards)
        it.destroy(lock(it, during, []))
        self.assertEqual(len(it.held_guards), mark, "a dropped guard leaves the list")
        lock(it, during, [])
        it.poison_guards(mark)
        self.assertEqual(len(it.held_guards), mark)
        self.assertEqual(lock(it, during, []).code, "concurrency.poisoned")
        self.assertEqual(lock(it, before, []).code, "mutex.deadlock", "the guard taken before the mark keeps its lock")
        it.destroy(kept)
        self.assertIsInstance(lock(it, before, []), intrinsics.GuardVal, "released by its own guard, it locks again")


if __name__ == "__main__":
    unittest.main()
