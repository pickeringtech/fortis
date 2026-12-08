"""v0.3 R19 (X-929): the headers a request's `Credentials` hold, by the dispatcher's rule, over the table
`fortis-runtime/tests/credentials.rs` reads too (tests/cases/http/credentials.json); and which requests the host asks
its authenticator about (`needs_caller`)."""
import unittest

from support import table_tests
from interpreter import dispatch as d
from interpreter.metrics import Registry  # noqa: F401  (the dispatcher's modules load as the host loads them)


def check(test, headers, expect):
    test.assertEqual([list(p) for p in d.credential_headers([tuple(h) for h in headers])], expect)


class Credentials(unittest.TestCase):
    def test_needs_caller_only_for_a_route_with_auth(self):
        routes = [d.Route("GET", "/orders", [("literal", "orders")], auth=True), d.Route("GET", "/about", [("literal", "about")])]
        self.assertTrue(d.needs_caller(routes, "GET", "/orders?page=2"))
        self.assertFalse(d.needs_caller(routes, "GET", "/about"))
        self.assertFalse(d.needs_caller(routes, "POST", "/orders"))
        self.assertFalse(d.needs_caller(routes, "GET", "/nothing"))
        self.assertFalse(d.needs_caller(routes, "GET", "/a/../orders"))


table_tests(Credentials, "http/credentials.json", check)


if __name__ == "__main__":
    unittest.main()
