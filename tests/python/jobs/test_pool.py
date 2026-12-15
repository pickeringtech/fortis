"""Platform 5.5 (X-1410): a served host's jobs, on the interpreter's pool of job workers (interpreter/jobs.py `Pool`): what
is enqueued runs on the workers by itself, each job within its concurrency; a stop drops what waits and refuses more,
and a run still running at the deadline is named. Every wait has a deadline a loaded machine meets; nothing sleeps
to let work happen. fortis-runtime/src/jobs.rs and tests/server.rs check the Rust host the same ways."""
import threading
import time
import unittest

import support  # noqa: F401  (the repository on the import path)

from interpreter import jobs


def until(condition, seconds=20.0):
    deadline = time.monotonic() + seconds
    while not condition():
        if time.monotonic() > deadline:
            raise AssertionError("the condition did not hold within the deadline")
        time.sleep(0.005)


class Pool(unittest.TestCase):
    def test_what_is_enqueued_runs_on_the_workers_within_its_concurrency(self):
        ran, lock = [], threading.Lock()
        running, most = [0], [0]

        def execute(run):
            with lock:
                running[0] += 1
                most[0] = max(most[0], running[0])
            time.sleep(0.01)
            with lock:
                running[0] -= 1
                ran.append(run.payload)
            return None, False
        reports = []
        pool = jobs.Pool(jobs.Core([jobs.Spec("m.Shop.send", concurrency=2)], time.time_ns()), 4, execute, lambda r: reports.append(r) or r)
        pool.begin()
        for i in range(6):
            self.assertIsNone(pool.enqueue(0, str(i)))
        until(lambda: len(reports) == 6)
        self.assertEqual(pool.stop(), [])
        self.assertEqual(pool.wait_idle(20), [])
        self.assertEqual(sorted(ran), [str(i) for i in range(6)])
        self.assertLessEqual(most[0], 2)
        self.assertTrue(all(r.outcome == "succeeded" and r.trigger == "queue" and len(r.run) == 32 for r in reports))
        self.assertEqual(pool.enqueue(0, "7"), jobs.STOPPING)

    def test_a_stop_drops_a_waiting_retry_and_names_a_run_still_running_at_the_deadline(self):
        release = threading.Event()
        started = threading.Event()

        def execute(run):
            if run.payload == "slow":
                started.set()
                release.wait(20)
                return None, False
            return "mail.refused", False
        reports = []
        spec = jobs.Spec("m.Shop.send", attempts=2, backoff_ns=3_600_000_000_000, max_backoff_ns=3_600_000_000_000, concurrency=2)
        pool = jobs.Pool(jobs.Core([spec], time.time_ns()), 4, execute, lambda r: reports.append(r) or r)
        pool.begin()
        pool.enqueue(0, "refused")
        until(lambda: any(r.outcome == "retrying" for r in reports))
        pool.enqueue(0, "slow")
        self.assertTrue(started.wait(20))
        self.assertEqual(pool.stop(), [(0, 1)])
        left = pool.wait_idle(0.2)
        self.assertEqual([r.payload for r in left], ["slow"])
        release.set()
        self.assertEqual(pool.wait_idle(20), [])


class Timeout(unittest.TestCase):
    def test_a_run_past_its_timeout_fails_job_timeout_and_is_retried(self):
        spec = jobs.Spec("m.Shop.send", attempts=2, timeout_ns=50_000_000)
        driver = jobs.Driver(jobs.Core([spec], 0), 0)
        driver.enqueue(0, "1")
        slow = lambda run: (time.sleep(0.3), (None, False))[1]
        ran = driver.run_jobs(slow, lambda r: r)
        self.assertEqual([(r.outcome, r.code) for r in ran], [("retrying", jobs.TIMEOUT)])
        quick = jobs.Driver(jobs.Core([jobs.Spec("m.Shop.send", timeout_ns=10_000_000_000)], 0), 0)
        quick.enqueue(0, "1")
        self.assertEqual([(r.outcome, r.code) for r in quick.run_jobs(lambda run: (None, False), lambda r: r)], [("succeeded", None)])


if __name__ == "__main__":
    unittest.main()
