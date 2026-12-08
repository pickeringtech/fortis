"""D-1166: which hosts a client limited to loopback may reach (a test's `Network`, R13): the shared table
tests/cases/http/loopback_hosts.json, which fortis-runtime's tests/loopback_hosts.rs reads too."""
import unittest

from support import table_tests
from interpreter import http_client


def check(test, data, expect):
    test.assertEqual(http_client.loopback_host(data["host"]), expect, data["host"])


class LoopbackHosts(unittest.TestCase):
    pass


table_tests(LoopbackHosts, "http/loopback_hosts.json", check)


if __name__ == "__main__":
    unittest.main()
