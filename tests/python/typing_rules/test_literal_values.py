"""LR 3.5, 6.3, 6.10 and 8.4: an integer literal inside an optional, a tuple or a record is an `Int` wherever a type
holds it for later values, branches join their parts by the hull, a literal-built value's parts count where a type is
expected, and only a `List` or `Map` of a declared `fn` element type holds different lambdas (D-2570, D-2572, D-3052).
The shared table runs on both checkers (compiler/crates/fortis-types/tests/literal_values.rs)."""
import unittest
from support import table_tests
from mopup.test_checker import check


class LiteralValues(unittest.TestCase):
    pass


table_tests(LiteralValues, "types/literal_values.json", check)


if __name__ == "__main__":
    unittest.main()
