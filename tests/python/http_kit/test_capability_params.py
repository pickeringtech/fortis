"""Platform 4.1, LR 11.6 (D-2332): a capability enters a program only through `main`, so an endpoint parameter of a
capability type is `E-HTTP-002`, from the shared table `tests/cases/http/capability_params.json` that
compiler/crates/fortis-types/tests/http_capability_params.rs reads too."""
import unittest
from support import table_tests
from mopup.test_checker import check


class CapabilityParams(unittest.TestCase):
    pass


table_tests(CapabilityParams, "http/capability_params.json", check)


class OneRecord(unittest.TestCase):
    def test_a_refused_parameter_has_one_record(self):
        # the binding rules add none of their own to a parameter the authority rule refuses: not `is not Decodable` for
        # `Shared[Network?]`, not E-HTTP-004 for a template naming one (the outside review's Antigravity finding)
        from checker.check import check_source
        from mopup.test_checker import LIB
        source = ("import fortis.host { Network }\nimport fortis.http.server { PublicApi, get }\n\n"
                  "@get(\"/a\")\nexport PublicApi func a(net: Shared[Network?]) Int => 1\n\n"
                  "@get(\"/b/{network}\")\nexport PublicApi func b(network: Network) Int => 1\n")
        records = check_source(LIB, source, "mopup.ft")
        self.assertEqual(sorted((r["code"], r["fields"]["subject"]) for r in records), [("E-HTTP-002", "net"), ("E-HTTP-002", "network")], records)
