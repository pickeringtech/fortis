"""The release check's service harness (conformance/tools/service_check.py; X-910): it starts the showcase again on
a fresh port when another process took the one it was given (D-1041), and judges only the service's own listener."""
import tempfile
import unittest
from unittest import mock

from support import forall
import data_service_check as data_service
import hostcmd
import service_check as service


class FakeServed:
    """A service that could not bind its first `taken` ports."""
    made = []

    def __init__(self, taken):
        self.taken = taken
        self.closed = False
        FakeServed.made.append(self)

    def wait_bound(self):
        if len(FakeServed.made) <= self.taken:
            raise service.PortTaken(0)
        return True

    def close(self):
        self.closed = True


class Started(unittest.TestCase):
    def start(self, taken):
        FakeServed.made = []
        with mock.patch.object(service, "Served", lambda cmd, variables, files=None: FakeServed(taken)):
            return service.started(["program"], {})

    @forall(lambda r: r.randrange(0, service.ATTEMPTS), cases=20)
    def test_a_taken_port_is_tried_again_on_a_fresh_one(self, taken):
        served, bound = self.start(taken)
        self.assertTrue(bound)
        self.assertEqual(len(FakeServed.made), taken + 1)
        self.assertTrue(all(s.closed for s in FakeServed.made[:-1]))
        self.assertFalse(served.closed)

    def test_after_every_attempt_is_taken_the_last_is_returned_unbound(self):
        served, bound = self.start(service.ATTEMPTS)
        self.assertFalse(bound)
        self.assertEqual(len(FakeServed.made), service.ATTEMPTS)
        self.assertIs(served, FakeServed.made[-1])

    def test_ports_come_from_below_the_ephemeral_range(self):
        for _ in range(50):
            self.assertTrue(20000 <= service.free_port() <= 32767)


class ProcessGroup(unittest.TestCase):
    """X-1232: every served program the harness stops is started in a process group of its own on Windows, since a
    Ctrl-Break sent to a process that leads no group reaches every process on the console, the harness included."""

    def started_with(self, make, host_is_windows):
        with mock.patch.object(service.subprocess, "Popen") as popen, \
                mock.patch.object(hostcmd, "windows", return_value=host_is_windows), \
                tempfile.TemporaryDirectory() as root:
            served = make(root)
            try:
                return popen.call_args.kwargs
            finally:
                served.close()

    def test_each_served_kind_takes_its_own_group_on_windows_and_nothing_new_elsewhere(self):
        for name, make in (("Served", lambda root: service.Served(["program"], {})),
                           ("PersistentServed", lambda root: data_service.PersistentServed(["program"], {}, root))):
            with self.subTest(name):
                self.assertEqual(self.started_with(make, True).get("creationflags"), hostcmd.CREATE_NEW_PROCESS_GROUP)
                self.assertNotIn("creationflags", self.started_with(make, False))


if __name__ == "__main__":
    unittest.main()
