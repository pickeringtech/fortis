import support
import unittest
from support import table_tests
from mopup.test_checker import check

# LR 8.2, D-1438: the types written in a lambda may name the enclosing function's type parameters.
class LambdaTypeParameters(unittest.TestCase): pass
table_tests(LambdaTypeParameters, "names/lambda_type_params.json", check)
