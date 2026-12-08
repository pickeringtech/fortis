"""X-950 (W4): where a host listens, over the table fortis-runtime's `server::listen_address` shares
(tests/cases/http/listen.json): loopback unless the call names another IPv4 or IPv6 literal, and loopback for a
test's `Network` whatever it names; anything that is no IP literal is None (`runtime.port_unavailable`)."""
import unittest

from support import table_tests
from interpreter import intrinsics
from interpreter.test_capabilities import TestCapability
from interpreter.values import Capability


def check(test, data, expect):
    network = TestCapability("network", state={"loopback": True}) if data["loopback"] else Capability("network")
    test.assertEqual(intrinsics.listen_address(network, data["address"]), expect)


class Listen(unittest.TestCase):
    pass


table_tests(Listen, "http/listen.json", check)


if __name__ == "__main__":
    unittest.main()
