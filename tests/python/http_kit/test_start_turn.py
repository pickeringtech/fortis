"""D-1153 (LR 12.7, Platform 2.3): the program and a started server's handlers take turns, and every turn comes back.
The table fortis-vm's tests/start_turn.rs reads, here on the interpreter, each row in a process under a deadline."""
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import threading
import unittest

from support import ROOT, table_tests
import hostcmd


class StartTurn(unittest.TestCase):
    pass


def check(test, data, expect):
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "turn.ft")
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(data["source"])
        p = subprocess.run([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "test", path],
                           capture_output=True, text=True, timeout=180, encoding="utf-8")
    summary = [json.loads(line) for line in p.stdout.splitlines() + p.stderr.splitlines()
               if line.startswith("{") and '"test-summary"' in line]
    test.assertTrue(summary, p.stdout + p.stderr)
    test.assertEqual({k: summary[-1][k] for k in ("failed", "passed")}, expect, p.stdout + p.stderr)


table_tests(StartTurn, "http/start_turn.json", check)


class StartDeadline(unittest.TestCase):
    """X-960: a started server's stop ends at its shutdown deadline: with a handler still running the process exits 1,
    with the host's record and one failure line, and with no wait for the handler. Natively and on the VM,
    fortisc's tests/start_deadline.rs runs the same table. A request arrives while the program computes, so its handler
    starts when the stop gives up the turn."""


# The marker of a poke the host refused because the stop had begun: the row's case (a request in flight at the stop)
# did not happen, as when a loaded machine reads the request only after the program's three seconds of computing.
LATE_POKE = "http.stopping"



def wait_for_listener(process, port, seconds=120):
    """Bound interpreter checking/bootstrap separately from the row's shutdown deadline (D-1730)."""
    deadline = time.monotonic() + seconds
    while process.poll() is None and time.monotonic() < deadline:
        try:
            return socket.create_connection(("127.0.0.1", port), timeout=1)
        except OSError:
            time.sleep(0.05)
    return None


def deadline_attempt(test, data, expect):
    """One run of the row's program with a request sent while it computes: its exit code, stdout and stderr."""
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    with tempfile.TemporaryDirectory() as d:
        path = os.path.join(d, "deadline.ft")
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(data["source"].replace("PORT", str(port)))
        p = subprocess.Popen([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "run", path],
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8")
        try:
            poke = wait_for_listener(p, port)
            if poke is None:
                alive = p.poll() is None
                if alive:
                    p.kill()
                out, err = p.communicate(timeout=10)
                test.fail(f"listener startup {'timed out after 120 seconds' if alive else 'exited early'} "
                          f"(exit {p.returncode}); stdout: {out!r}; stderr: {err!r}")
            poke.sendall(b"GET /hang HTTP/1.1\r\nHost: t\r\n\r\n")
            # the process must end without waiting on the handler, which never ends: it may not sit idle (asleep, no CPU
            # spent) for the row's seconds; computing, or waiting for a CPU on a loaded machine, is not waiting on it
            got = {}
            reader = threading.Thread(target=lambda: got.update(zip(("out", "err"), p.communicate())))
            reader.start()
            ended = hostcmd.wait_working(p, expect["within_seconds"])
            if not ended:
                p.kill()
            reader.join(60)
            poke.close()
            out, err = got.get("out", ""), got.get("err", "")
            if not ended:
                test.fail(f"the process sat idle for {expect['within_seconds']} s without ending: it waited on the handler; "
                          f"stdout: {out!r}; stderr: {err!r}")
        finally:
            if p.poll() is None:
                p.kill()
                p.wait(timeout=10)
    return p.returncode, out, err


def deadline(test, data, expect):
    for _ in range(3):
        code, out, err = deadline_attempt(test, data, expect)
        if LATE_POKE not in err:
            break
    test.assertEqual(code, expect["exit"], out + err)
    for text in expect["printed"]:
        test.assertIn(text, out)
    for text in expect["not_printed"]:
        test.assertNotIn(text, out)
    for text in expect["reported"]:
        test.assertIn(text, err)


table_tests(StartDeadline, "http/start_deadline.json", deadline)


class QueuedDuration(unittest.TestCase):
    def test_a_queued_request_is_timed_from_its_arrival(self):
        """A request that waits for the baton is timed from when the host had it, as fortis-runtime's dispatcher times
        it (D-1126): the queued `GET /inner` of this program takes about its 3 s wait on every backend, and the access
        record and `/metrics` read that one duration."""
        fixture = os.path.join(str(ROOT), "conformance", "programs", "http_test_timeout_mid_handler.ft")
        p = subprocess.run([sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "test", fixture],
                           capture_output=True, text=True, timeout=180, encoding="utf-8")
        access = [json.loads(line) for line in (p.stdout + p.stderr).splitlines() if line.startswith("{") and '"access"' in line]
        inner = [float(r["duration"]) for r in access if r.get("route") == "/inner" and r.get("status") == 200]
        self.assertTrue(inner, p.stdout + p.stderr)
        self.assertGreater(inner[0], 1.0, inner)


class ListenerStartup(unittest.TestCase):
    """D-1730: bootstrap has its own bound, separate from the shutdown assertion."""
    def test_slow_bootstrap_can_listen_after_thirty_seconds(self):
        from unittest.mock import Mock, patch
        process, connection = Mock(), object()
        process.poll.return_value = None
        with patch(__name__ + ".time.monotonic", side_effect=[0, 31, 32]), \
             patch(__name__ + ".time.sleep"), \
             patch(__name__ + ".socket.create_connection", side_effect=[OSError(), connection]):
            self.assertIs(wait_for_listener(process, 12345), connection)

    def test_startup_deadline_ends_the_wait(self):
        from unittest.mock import Mock, patch
        process = Mock()
        process.poll.return_value = None
        with patch(__name__ + ".time.monotonic", side_effect=[0, 120]), \
             patch(__name__ + ".socket.create_connection") as connect:
            self.assertIsNone(wait_for_listener(process, 12345))
            connect.assert_not_called()

    def test_startup_failure_includes_child_output(self):
        from unittest.mock import Mock, patch
        process = Mock(returncode=2)
        process.poll.return_value = 2
        process.communicate.return_value = ("", "broken source")
        with patch(__name__ + ".subprocess.Popen", return_value=process), \
             patch(__name__ + ".wait_for_listener", return_value=None):
            with self.assertRaisesRegex(AssertionError, "exited early.*broken source"):
                deadline_attempt(self, {"source": "func main() {}"}, {"within_seconds": 1})

    def test_early_exit_ends_the_wait(self):
        from unittest.mock import Mock, patch
        process = Mock()
        process.poll.return_value = 1
        with patch(__name__ + ".socket.create_connection") as connect:
            self.assertIsNone(wait_for_listener(process, 12345))
            connect.assert_not_called()


if __name__ == "__main__":
    unittest.main()
