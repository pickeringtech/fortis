"""D-922, D-926 and D-927: a type parameter named like a variant makes the bare variant ambiguous (LR 9.7), and each
correction E-EFF-060, E-OBL-005 and E-OBL-001 gives checks when applied as written; shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import check

class Rc2Corrections(unittest.TestCase):
    pass

table_tests(Rc2Corrections, "types/rc2_corrections.json", check)
