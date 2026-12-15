"""D-2547: a `for` over a list's element, or a field of one, reads it as over the place itself (LR 7.5): the loop lends
the items and the list keeps them, each `cleanup` running once, when the list ends. The rows are shared with the VM
(compiler/crates/fortis-vm/tests/element_loops.rs)."""
import unittest
from support import table_tests
from runtime_edges.test_contract_lambdas import check


class ElementLoops(unittest.TestCase):
    pass


table_tests(ElementLoops, "runtime/element_loops.json", check)
