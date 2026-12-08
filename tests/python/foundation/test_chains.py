"""conformance/tools/chains.py: a step's native builds one at a time across threads and processes, sections whose checks
keep their printed order, and a captured child's output written where the child would have written it."""
import multiprocessing
import os
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

import chains


class Sections(unittest.TestCase):
    def test_checks_are_replayed_in_the_order_of_the_sections(self):
        seen = []

        def section(name, delay, n):
            def run(expect):
                time.sleep(delay)
                for i in range(n):
                    expect(f"{name} {i}", True, detail=name)
                return name
            return run
        values = chains.sections([section("a", 0.05, 2), section("b", 0.0, 1), section("c", 0.02, 3)],
                                 lambda *a, **k: seen.append((a, k)), 3)
        self.assertEqual(values, ["a", "b", "c"])
        self.assertEqual([a[0] for a, _ in seen], ["a 0", "a 1", "b 0", "c 0", "c 1", "c 2"])
        self.assertEqual(seen[0][1], {"detail": "a"})

    def test_a_section_that_raises_stops_the_replay_there_as_it_would_have_run(self):
        seen = []

        def bad(expect):
            expect("bad 0", True)
            raise RuntimeError("broken")
        with self.assertRaises(RuntimeError):
            chains.sections([lambda e: e("first", True), bad, lambda e: e("after", True)], lambda *a: seen.append(a[0]), 3)
        self.assertEqual(seen, ["first", "bad 0"])


def hold(kind, seconds, queue):
    with chains.native_lock(kind):
        queue.put(("in", time.monotonic()))
        time.sleep(seconds)
        queue.put(("out", time.monotonic()))


class NativeLock(unittest.TestCase):
    def test_native_builds_of_a_step_wait_for_each_other_across_processes(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(chains, "LOCKS", tmp):
            ctx = multiprocessing.get_context("fork" if os.name == "posix" else "spawn")
            queue = ctx.Queue()
            procs = [ctx.Process(target=hold, args=("prod", 0.2, queue)) for i in range(3)]
            for p in procs:
                p.start()
            for p in procs:
                p.join(30)
            events = sorted(queue.get(timeout=5) for _ in range(6))
            spans = sorted([(t, kind) for kind, t in events])
            depth = 0
            for _, kind in spans:
                depth += 1 if kind == "in" else -1
                self.assertLessEqual(depth, 1)
            self.assertEqual(sorted(os.listdir(tmp)), ["native-prod.lock"])

    def test_the_two_build_directories_do_not_wait_for_each_other(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(chains, "LOCKS", tmp):
            with chains.native_lock("prod"):
                done = []

                def other():
                    with chains.native_lock("build"):
                        done.append(True)
                t = threading.Thread(target=other)
                t.start()
                t.join(5)
                self.assertEqual(done, [True])
            self.assertEqual(sorted(os.listdir(tmp)), ["native-build.lock", "native-prod.lock"])


class Replay(unittest.TestCase):
    def test_bytes_go_straight_to_the_standard_streams(self):
        with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
            saved = os.dup(1), os.dup(2)
            try:
                os.dup2(out.fileno(), 1)
                os.dup2(err.fileno(), 2)
                chains.replay((b"one\ntwo\n", "érr\n"))
            finally:
                os.dup2(saved[0], 1)
                os.dup2(saved[1], 2)
                os.close(saved[0])
                os.close(saved[1])
            out.seek(0)
            err.seek(0)
            self.assertEqual(out.read(), b"one\ntwo\n")
            self.assertEqual(err.read(), "érr\n".encode("utf-8"))


if __name__ == "__main__":
    unittest.main()
