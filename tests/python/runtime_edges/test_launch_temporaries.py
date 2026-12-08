"""D-150.3 (12.3, 7.9, X-251): a directly launched call's task owns the temporaries that are its arguments, until
its body has run, and drops them newest first; cancelled before it starts, it drops them then. The VM runs the same
table (fortis-vm tests/launch_temporaries.rs) and native code lowers it (fortis-lower tests/launch_temporaries.rs)."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check


class LaunchTemporaries(unittest.TestCase):
    pass


table_tests(LaunchTemporaries, "runtime/launch_temporaries.json", check)
