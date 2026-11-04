"""D-913 and D-915: a method on a type parameter needs a bound that declares it (LR 6.10), and E-EFF-060 explains an
open failure set no `fails` clause can list (LR 10.1); shared with Rust."""
import unittest
from support import table_tests
from mopup.test_checker import check

class TypeParameterMethods(unittest.TestCase):
    pass

table_tests(TypeParameterMethods, "types/type_parameter_methods.json", check)
